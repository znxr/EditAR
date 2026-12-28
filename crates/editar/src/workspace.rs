use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc::unbounded};
use gpui::{
    Action, Bounds, ClickEvent, DismissEvent, DragMoveEvent, EntityId, FocusHandle, Focusable,
    MouseButton, PathPromptOptions, PromptLevel, ScrollHandle, StyleRefinement, Subscription, Task,
    canvas,
};
use notify::{RecursiveMode, Watcher};
use serde_json::{Value, json};
use ui::{CountBadge, FocusNext, FocusPrevious, ResizeHandle, Tab, menu::Cancel, prelude::*};

use crate::vim::{
    self,
    ex::Order,
    view::{
        Alternate, CloseWithoutSaving, Help as VimHelp, PanelDown, PanelLeft, PanelNext,
        PanelRight, PanelUp, Reload, SaveAndClose,
    },
};
use crate::{
    actions,
    agent::catalog::CatalogView,
    agent::{AgentEvent, AgentPanel},
    api::{self, ApiPanel, ApiStore, RequestView},
    caption_buttons::CaptionButtons,
    commands::{self, Custom, RunCustom},
    cryo,
    debug::{self, DebugEvent, Debugger},
    docker::{self, DockerPanel},
    editor::buffer::Selection,
    editor::syntax::Lang,
    editor::view::caret_point,
    editor::{self, Editor, EditorEvent},
    explorer::{Explorer, file_icon},
    git::compare::ComparePanel,
    git::conflicts,
    git::diff::{DiffView, Side},
    git::graph::GitGraph,
    git::panel::GitPanel,
    git::pulls::{PullsPanel, view::PullView},
    git::{self, Git, GitEvent, film::FilmView},
    hunt::HuntView,
    language::lsp::{Lsp, LspEvent, from_uri},
    language::problems::{Dock, ProblemsPanel},
    language::store::StoreView,
    onboarding::{Onboarding, TourEvent},
    palette::{Item as Entry, Origin, Palette, Places, Source},
    remote,
    report::{self, ReportView},
    search::{self, Search},
    settings,
    settings::icons_view::IconsView,
    settings::schema,
    settings::themes::ThemesView,
    settings::view::{Section, SettingsView},
    settings::vscode::{self, ImportView},
    terminal::panel::{NewTerminal, PanelEvent, SplitDown, SplitRight, TerminalPanel},
    terminal::{Profile, TerminalEvent},
    tests::{self, Scope, TestEvent, Tests},
    tickets::{
        new::{Made, NewTicket},
        panel::TicketsPanel,
        view::TicketView,
    },
    viewer::figures,
    viewer::forms,
    viewer::image_view::{self, ImageView},
    viewer::log_view::{LogView, is_log},
    viewer::preview,
    viewer::toolbox::{self, ToolboxView},
    window_frame::window_frame,
};

mod assist;
pub mod bridge;
mod center;
mod chrome;
mod closing;
pub mod crew;
mod eyes;
pub mod folders;
mod handy;
pub mod history;
mod inner;
use crate::git::panel::Job;
pub use inner::RepoChoice;
mod layout;
mod panes;
mod pickers;
mod pilot;
mod running;
mod tabs;
pub mod updates;
mod vim_mode;

gpui::actions!(
    workspace,
    [
        OpenPalette,
        OpenFiles,
        GoToLine,
        GoToSymbol,
        NextResult,
        PreviousResult,
        GoToProjectSymbol,
        ToggleInlayHints,
        ToggleLenses,
        OpenFolder,
        OpenFile,
        OpenRecent,
        NewFile,
        Save,
        SaveAs,
        SaveAll,
        CloseTab,
        CloseOthers,
        CloseAll,
        SplitEditorRight,
        SplitEditorDown,
        NextGroup,
        PreviousGroup,
        MoveToNextGroup,
        JoinGroups,
        PinTab,
        MoveTabLeft,
        MoveTabRight,
        MoveTabToStart,
        MoveTabToEnd,
        ReopenTab,
        NextTab,
        PreviousTab,
        ToggleSidebar,
        ToggleAgent,
        StartParallel,
        NextTask,
        ZoomAgent,
        ShowExplorer,
        ShowSearch,
        EditResults,
        SearchShape,
        ShowGit,
        ShowApi,
        ToggleView,
        OpenGraph,
        FileHistory,
        SwitchBranch,
        SwitchRepository,
        NextRepository,
        Commit,
        CommitAndPush,
        AmendCommit,
        WriteCommit,
        SplitCommits,
        Push,
        Pull,
        Fetch,
        StageAll,
        UnstageAll,
        StageFile,
        UnstageFile,
        DiscardFile,
        StashChanges,
        ApplyStash,
        DeleteStash,
        UndoCommit,
        NewPull,
        CreateFile,
        CreateFolder,
        RenameFile,
        DuplicateFile,
        TrashFile,
        ShowInFolder,
        CopyRelativePath,
        OpenTerminalHere,
        NewChat,
        SwitchChat,
        ReplyToMessage,
        AskAside,
        CloseAside,
        WatchChild,
        GoBackInChat,
        BranchChat,
        UndoGoingBack,
        AttachFiles,
        StopAgent,
        NewRequest,
        OpenMenu,
        OpenSettings,
        OpenSettingsFile,
        SelectTheme,
        SelectLanguage,
        ShowProblems,
        ShowCopilot,
        RestartServers,
        InstallServer,
        AskAgent,
        DiffWithHead,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ToggleBlame,
        ToggleFrameMeter,
        RevealActive,
        Quit,
        MoveSidebar,
        MoveAgent,
        ToggleActivityBar,
        LayoutSettings,
        ResetLayout,
        ToggleTerminal,
        ShowCompare,
        ShowPulls,
        ShowTickets,
        CreateTicket,
        ShowDocker,
        OpenToolbox,
        OpenReport,
        OpenHunt,
        OpenFilm,
        OpenThemes,
        OpenIcons,
        OpenAgents,
        OpenStore,
        ToggleMinimap,
        FindTodos,
        OpenGitSettings,
        RunProject,
        BuildProject,
        DebugProject,
        StopDebugger,
        RestartDebugger,
        StepOver,
        StepInto,
        StepOut,
        RunToCursor,
        ToggleBreakpoint,
        EditBreakpoint,
        ShowDebugger,
        ShowTests,
        RunAllTests,
        RunNearestTest,
        RunFileTests,
        RunFailedTests,
        RepeatTests,
        CoverTests,
        DebugNearestTest,
        StopTests,
        ToggleVim,
        ImportSettings,
        SelectProjectTheme,
        GoBack,
        GoForward,
        SaveWithoutFormatting,
        NewWindow,
        ToggleFullScreen,
        CopyPath,
        OpenKeymap,
        StartTour,
        StopServers,
        ToggleFocusMode,
        OpenCommands,
        ChangeRun,
        ChangeBuild,
        OpenRecentFile,
        CloseProject,
        CloseOtherWindows,
        CheckForUpdates,
        TrustProject,
        InstallUpdate,
        OpenAbout,
        AddFolder,
        SwitchFolder,
        CompareVersion,
        RestoreVersion,
        RestoreDeleted
    ]
);

fn activity_width() -> Rems {
    ui::fit(48., 38.)
}

const LEFT: &str = "left-dock";
const RIGHT: &str = "right-dock";

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Line(usize, usize),
    Range(Value),
}

#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    Run,
    Build,
    Debug,
}

#[derive(Clone)]
enum Item {
    Editor(Entity<Editor>),
    Diff(Entity<DiffView>),
    Pull(Entity<PullView>),
    Ticket(Entity<TicketView>),
    NewTicket(Entity<NewTicket>),
    Graph(Entity<GitGraph>),
    Settings(Entity<SettingsView>),
    Log(Entity<LogView>),
    Api(Entity<RequestView>),
    Image(Entity<ImageView>),
    Toolbox(Entity<ToolboxView>),
    Report(Entity<ReportView>),
    Hunt(Entity<HuntView>),
    Film(Entity<FilmView>),
    Themes(Entity<ThemesView>),
    Icons(Entity<IconsView>),
    Agents(Entity<CatalogView>),
    Store(Entity<StoreView>),
    Import(Entity<ImportView>),
}

impl Item {
    fn id(&self) -> EntityId {
        match self {
            Self::Editor(view) => view.entity_id(),
            Self::Diff(view) => view.entity_id(),
            Self::Pull(view) => view.entity_id(),
            Self::Ticket(view) => view.entity_id(),
            Self::NewTicket(view) => view.entity_id(),
            Self::Graph(view) => view.entity_id(),
            Self::Settings(view) => view.entity_id(),
            Self::Log(view) => view.entity_id(),
            Self::Api(view) => view.entity_id(),
            Self::Image(view) => view.entity_id(),
            Self::Toolbox(view) => view.entity_id(),
            Self::Report(view) => view.entity_id(),
            Self::Hunt(view) => view.entity_id(),
            Self::Film(view) => view.entity_id(),
            Self::Themes(view) => view.entity_id(),
            Self::Icons(view) => view.entity_id(),
            Self::Agents(view) => view.entity_id(),
            Self::Store(view) => view.entity_id(),
            Self::Import(view) => view.entity_id(),
        }
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Editor(view) => view.focus_handle(cx),
            Self::Diff(view) => view.focus_handle(cx),
            Self::Pull(view) => view.focus_handle(cx),
            Self::Ticket(view) => view.focus_handle(cx),
            Self::NewTicket(view) => view.focus_handle(cx),
            Self::Graph(view) => view.focus_handle(cx),
            Self::Settings(view) => view.focus_handle(cx),
            Self::Log(view) => view.focus_handle(cx),
            Self::Api(view) => view.focus_handle(cx),
            Self::Image(view) => view.focus_handle(cx),
            Self::Toolbox(view) => view.focus_handle(cx),
            Self::Report(view) => view.focus_handle(cx),
            Self::Hunt(view) => view.focus_handle(cx),
            Self::Film(view) => view.focus_handle(cx),
            Self::Themes(view) => view.focus_handle(cx),
            Self::Icons(view) => view.focus_handle(cx),
            Self::Agents(view) => view.focus_handle(cx),
            Self::Store(view) => view.focus_handle(cx),
            Self::Import(view) => view.focus_handle(cx),
        }
    }

    fn path(&self, cx: &App) -> Option<PathBuf> {
        match self {
            Self::Editor(view) => view.read(cx).path.clone(),
            Self::Image(view) => Some(view.read(cx).path.clone()),
            Self::Log(view) => Some(view.read(cx).path.clone()),
            _ => None,
        }
    }

    fn title(&self, cx: &App) -> (SharedString, IconName, Color) {
        let file = |title: SharedString| {
            let (icon, color) = file_icon(&title);
            (title, icon, color)
        };
        match self {
            Self::Editor(view) if view.read(cx).results.is_some() => {
                (view.read(cx).title.clone(), IconName::Search, Color::Accent)
            }
            Self::Editor(view) => file(view.read(cx).title.clone()),
            Self::Image(view) => file(
                view.read(cx)
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
                    .into(),
            ),
            Self::Log(view) => {
                let name = view
                    .read(cx)
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                (name.into(), IconName::List, Color::Warning)
            }
            Self::Api(view) => {
                let view = view.read(cx);
                (
                    view.title().into(),
                    IconName::Send,
                    api::method_color(view.method()),
                )
            }
            Self::Diff(view) => (
                view.read(cx).title.clone(),
                IconName::GitCompare,
                Color::Info,
            ),
            Self::Pull(view) => (
                view.read(cx).title(),
                IconName::GitPullRequest,
                Color::Success,
            ),
            Self::Ticket(view) => {
                let view = view.read(cx);
                let source = view.ticket.source;
                (view.title(), source.icon(), source.color())
            }
            Self::NewTicket(_) => ("New ticket".into(), IconName::Ticket, Color::Accent),
            Self::Graph(view) => match &view.read(cx).file {
                Some(file) => {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    (
                        format!("{name} history").into(),
                        IconName::History,
                        Color::Accent,
                    )
                }
                None => ("Git graph".into(), IconName::Workflow, Color::Accent),
            },
            Self::Settings(_) => ("Settings".into(), IconName::Settings, Color::Muted),
            Self::Toolbox(_) => ("Toolbox".into(), IconName::Wrench, Color::Accent),
            Self::Film(view) => {
                let name = view.read(cx).path.file_name().unwrap_or_default();
                let title = format!("Film: {}", name.to_string_lossy());
                (title.into(), IconName::History, Color::Accent)
            }
            Self::Hunt(_) => (
                "When did it break?".into(),
                IconName::History,
                Color::Accent,
            ),
            Self::Report(_) => ("Work summary".into(), IconName::Calendar, Color::Accent),
            Self::Themes(_) => ("Themes".into(), IconName::Palette, Color::Accent),
            Self::Icons(_) => ("Icons".into(), IconName::Palette, Color::Accent),
            Self::Agents(_) => ("Agents".into(), IconName::Bot, Color::Accent),
            Self::Store(_) => ("Language servers".into(), IconName::Zap, Color::Accent),
            Self::Import(_) => ("Import".into(), IconName::Download, Color::Accent),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Explorer,
    Search,
    Git,
    Compare,
    Pulls,
    Tickets,
    Api,
    Docker,
}

impl Panel {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Explorer, "Explorer"),
        (Self::Search, "Search"),
        (Self::Git, "Git"),
        (Self::Compare, "Compare"),
        (Self::Pulls, "Pulls"),
        (Self::Tickets, "Tickets"),
        (Self::Api, "Api"),
        (Self::Docker, "Docker"),
    ];
}

struct Toast {
    id: usize,
    text: SharedString,
    error: bool,
}

struct Modal {
    view: Entity<Palette>,
    previous: Option<FocusHandle>,
    _subscription: Subscription,
}

pub struct Workspace {
    pub root: Option<Arc<Path>>,
    folders: Vec<folders::Folder>,
    spare: Vec<Subscription>,
    helped: Option<Vec<String>>,
    pub git: Entity<Git>,
    pub lsp: Option<Entity<Lsp>>,
    explorer: Entity<Explorer>,
    search: Entity<Search>,
    git_panel: Entity<GitPanel>,
    api: Entity<ApiStore>,
    api_panel: Entity<ApiPanel>,
    agent: Entity<AgentPanel>,
    compare: Entity<ComparePanel>,
    pulls: Entity<PullsPanel>,
    tickets: Entity<TicketsPanel>,
    docker: Entity<DockerPanel>,
    terminals: Entity<TerminalPanel>,
    bottom: bool,
    calm: Option<(bool, bool, bool)>,
    pilot: pilot::Pilot,
    problems: Entity<ProblemsPanel>,
    pub debugger: Entity<Debugger>,
    pub tests: Entity<Tests>,
    dock: Dock,
    pressed: Option<gpui::Keystroke>,
    tour: Option<Entity<Onboarding>>,
    jobs: Vec<Entity<ImportView>>,
    trail: Vec<(PathBuf, usize, usize)>,
    trail_at: usize,
    pub compare_from: Option<PathBuf>,
    items: Vec<Item>,
    panes: panes::Panes,
    pinned: usize,
    update_open: bool,
    asking_trust: bool,
    restoring: bool,
    depth: u64,
    thrift: Option<Task<()>>,
    repo_at: usize,
    repo_scroll: gpui::UniformListScrollHandle,
    active: usize,
    closed: Vec<PathBuf>,
    recent: VecDeque<PathBuf>,
    panel: Panel,
    left: bool,
    right: bool,
    left_width: Pixels,
    right_width: Pixels,
    modal: Option<Modal>,
    crew: Vec<crew::Mate>,
    mate: Option<usize>,
    visited: (Vec<(PathBuf, Target)>, usize),
    runs: (Option<PathBuf>, Rc<Vec<actions::FileAction>>),
    project_runs: Rc<Vec<(PathBuf, Vec<actions::FileAction>)>>,
    assigned: Vec<actions::FileAction>,
    scattered: bool,
    toasts: Vec<Toast>,
    next_toast: usize,
    moving: bool,
    tabs: ScrollHandle,
    tab_glide: Option<Instant>,
    tab_widths: Rc<RefCell<HashMap<EntityId, Pixels>>>,
    settling: Option<Task<()>>,
    chip: Rc<Cell<Bounds<Pixels>>>,
    autosaves: HashMap<EntityId, Task<()>>,
    drafts: HashMap<EntityId, Task<()>>,
    glass: Option<bool>,
    shared: Option<(EntityId, usize, Option<Selection>)>,
    frames: VecDeque<Instant>,
    waiters: HashMap<PathBuf, Vec<Box<dyn Send>>>,
    focus: FocusHandle,
    subscriptions: HashMap<EntityId, Subscription>,
    _subscriptions: Vec<Subscription>,
}

pub fn act(
    window: &mut Window,
    cx: &mut App,
    run: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    window.defer(cx, move |window, cx| {
        if let Some(Some(workspace)) = window.root::<Workspace>() {
            workspace.update(cx, |workspace, cx| run(workspace, window, cx));
        }
    });
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub fn new(root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        settings::enter(
            root.as_ref()
                .and_then(|root| crate::os::real(root).ok())
                .as_deref(),
            cx,
        );
        let git = cx.new(|cx| Git::new(None, cx));
        let explorer = cx.new(Explorer::new);
        let search = cx.new(Search::new);
        let git_panel = cx.new(|cx| GitPanel::new(git.clone(), cx));
        let api = cx.new(|_| ApiStore::new());
        let api_panel = cx.new(|cx| ApiPanel::new(api.clone(), cx));
        let home: Arc<Path> = crate::os::home().into();
        let weak = cx.weak_entity();
        let terminals = cx.new(|cx| TerminalPanel::new(weak.clone(), home.to_path_buf(), cx));
        let tests = cx.new(Tests::new);
        let agent = cx.new(|cx| AgentPanel::new(weak, tests.clone(), home, cx));
        agent.update(cx, |agent, _| {
            agent.window = window.window_handle().downcast()
        });
        let compare = cx.new(|cx| ComparePanel::new(git.clone(), cx));
        let pulls = cx.new(|cx| PullsPanel::new(git.clone(), cx));
        let tickets = cx.new(|cx| TicketsPanel::new(git.clone(), cx));
        agent.update(cx, |agent, cx| {
            agent.set_place(git.clone(), pulls.clone(), cx)
        });
        let docker = cx.new(DockerPanel::new);
        let debugger = cx.new(Debugger::new);
        let copilot = crate::copilot::shared(cx);
        let panel = settings::text("sidebar_panel", cx);
        let panel = Panel::ALL
            .iter()
            .find(|(_, name)| *name == panel)
            .map_or(Panel::Explorer, |(panel, _)| *panel);
        let running = terminals.downgrade();
        let keys = cx.entity().downgrade();
        let subscriptions = vec![
            cx.subscribe_in(&debugger, window, Self::on_debug),
            cx.subscribe_in(&tests, window, Self::on_tests),
            cx.observe(&debugger, |_, _, cx| cx.notify()),
            cx.observe(&copilot, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &terminals,
                window,
                |this, _, event, window, cx| match event {
                    PanelEvent::Empty if this.dock == Dock::Terminal => {
                        this.hide_terminal(window, cx)
                    }
                    PanelEvent::Empty => {}
                },
            ),
            cx.intercept_keystrokes(move |event, window, cx| {
                let held = event.keystroke.modifiers;
                let name = event.keystroke.key.as_str();
                let plain = held.control && !held.shift && !held.platform
                    || held.alt && !held.control && !held.platform && !held.shift;
                let Some(view) = running
                    .upgrade()
                    .and_then(|panel| panel.read(cx).focused(window, cx))
                    .filter(|_| plain || name.starts_with('f') && name.len() > 1)
                else {
                    return;
                };
                let app = view.read(cx).fills_screen();
                let kept = if app {
                    vec!["`"]
                } else {
                    vec![
                        "`", "p", "tab", ",", "=", "+", "-", "0", "pageup", "pagedown", "f1",
                    ]
                };
                let modal = keys
                    .upgrade()
                    .is_some_and(|workspace| workspace.read(cx).modal.is_some());
                let toggles = cx.key_bindings().borrow().bindings().any(|one| {
                    one.action().partial_eq(&ToggleTerminal)
                        && one.keystrokes().len() == 1
                        && one.keystrokes()[0].inner().unparse() == event.keystroke.unparse()
                });
                if !modal
                    && !toggles
                    && !kept.contains(&name)
                    && view.update(cx, |view, cx| view.typed(&event.keystroke, cx))
                {
                    cx.stop_propagation();
                }
            }),
            cx.subscribe(&agent, |this, _, event, cx| match event {
                _ if !settings::flag("agent_notify", cx) => {}
                AgentEvent::NeedsApproval(title) if !this.right => this.toast(
                    format!("The agent is waiting for your approval: {title}"),
                    false,
                    cx,
                ),
                AgentEvent::Finished if !this.right => this.toast("The agent finished", false, cx),
                _ => {}
            }),
            cx.on_focus_lost(window, |this, window, cx| this.refocus(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    settings::enter(this.root.as_deref(), cx);
                    this.refresh_git(cx);
                } else {
                    this.save_on_leave(cx);
                }
                this.pressed = None;
                let on = window.is_window_active();
                for lsp in this.servers() {
                    lsp.update(cx, |lsp, cx| lsp.focused(on, cx));
                }
            }),
            cx.observe_global::<settings::Settings>(|this, cx| {
                this.pilot_settle(cx);
                this.settings_changed(cx);
                this.find_assigned(cx);
                this.left_width = width("sidebar_width", cx);
                this.right_width = width("agent_width", cx);
                if this.right && !settings::flag("ai", cx) {
                    this.right = false;
                    this.talker().update(cx, |agent, _| agent.zoomed = false);
                }
                cx.notify();
            }),
            cx.on_app_quit(|this, cx| {
                this.catch_up(cx);
                async {}
            }),
        ];
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        let mut this = Self {
            root: None,
            folders: Vec::new(),
            spare: Self::watch_store(&git, &api, window, cx),
            helped: None,
            git,
            lsp: None,
            explorer,
            search,
            git_panel,
            api,
            api_panel,
            agent,
            items: Vec::new(),
            panes: Default::default(),
            pinned: 0,
            update_open: false,
            asking_trust: false,
            restoring: false,
            depth: settings::get("inner_repos", cx).as_u64().unwrap_or(0),
            thrift: None,
            repo_at: 0,
            repo_scroll: Default::default(),
            active: 0,
            closed: Vec::new(),
            recent: VecDeque::new(),
            runs: Default::default(),
            project_runs: Rc::default(),
            assigned: Vec::new(),
            scattered: false,
            panel,
            left: settings::flag("sidebar_open", cx),
            right: settings::flag("agent_open", cx) && settings::flag("ai", cx),
            compare,
            pulls,
            tickets,
            docker,
            terminals,
            bottom: false,
            calm: None,
            pilot: Default::default(),
            problems: cx.new(ProblemsPanel::new),
            debugger,
            tests,
            dock: Dock::Terminal,
            pressed: None,
            tour: None,
            jobs: Vec::new(),
            trail: Vec::new(),
            trail_at: 0,
            compare_from: None,
            left_width: width("sidebar_width", cx),
            right_width: width("agent_width", cx),
            modal: None,
            crew: Vec::new(),
            mate: None,
            visited: Default::default(),
            toasts: Vec::new(),
            next_toast: 0,
            moving: false,
            tabs: ScrollHandle::new(),
            tab_glide: None,
            tab_widths: Rc::default(),
            settling: None,
            chip: Rc::default(),
            autosaves: HashMap::new(),
            drafts: HashMap::new(),
            glass: None,
            shared: None,
            frames: VecDeque::new(),
            waiters: HashMap::new(),
            focus: cx.focus_handle(),
            subscriptions: HashMap::new(),
            _subscriptions: subscriptions,
        };
        this.watch_summary(window, cx);
        if let Some(root) = root {
            this.open_root(root, window, cx);
            if settings::flag("terminal_open", cx) {
                let before = window.focused(cx);
                this.show_terminal(window, cx);
                if let Some(before) = before {
                    window.focus(&before);
                }
            }
        }
        this
    }

    pub fn is_blank(&self) -> bool {
        self.root.is_none() && self.items.is_empty() && !self.is_split()
    }

    pub fn open_root(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root: Arc<Path> = crate::os::real(&root).unwrap_or(root).into();
        self.mount(root.to_path_buf(), window, cx);
        self.agent
            .update(cx, |agent, cx| agent.set_root(root.clone(), cx));
        self.find_crew(root.to_path_buf(), window, cx);
        self.compare_from = None;
        let path = root.to_string_lossy().into_owned();
        let session = settings::state()["sessions"][&path].clone();
        for other in crate::language::lsp::strings(&session["folders"])
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .filter(|other| other.is_dir())
        {
            self.mount(other, window, cx);
        }
        self.turn_to(&root, window, cx);
        let restore = settings::flag("restore_tabs", cx);
        if restore {
            self.restoring = true;
            self.restore_panes(&session, window, cx);
            self.restoring = false;
            if let Some(item) = self.items.get(self.active).cloned() {
                self.turn_to_item(&item, window, cx);
            }
        }
        self.recover(window, cx);
        folders::note_recent(&root);
        if self.right {
            self.agent.update(cx, |agent, cx| agent.opened(cx));
        }
        cx.notify();
    }

    fn disk_changed(&mut self, events: Vec<notify::Event>, cx: &mut Context<Self>) {
        let inside_git = |path: &Path| path.components().any(|part| part.as_os_str() == ".git");
        let relevant = |path: &Path| {
            !path
                .extension()
                .is_some_and(|extension| extension == "lock")
        };
        let paths: HashSet<PathBuf> = events
            .iter()
            .flat_map(|event| event.paths.iter().cloned())
            .filter(|path| !inside_git(path) || relevant(path))
            .collect();
        if paths.is_empty() {
            return;
        }
        remote::HURRY.store(true, std::sync::atomic::Ordering::Relaxed);
        let structural = events.iter().any(eyes::is_structural);
        if structural {
            self.explorer
                .update(cx, |explorer, cx| explorer.refresh(cx));
        }
        self.reload_editors(Some(&paths), cx);
        for root in self
            .folders
            .iter()
            .map(|folder| folder.root.clone())
            .filter(|root| paths.iter().any(|path| path.starts_with(root)))
            .collect::<Vec<_>>()
        {
            self.folder_changed(&root, &paths, &events, cx);
        }
        if structural {
            self.find_runs(cx);
        }
    }

    fn refresh_git(&self, cx: &mut Context<Self>) {
        self.folders
            .iter()
            .for_each(|folder| folder.shown_git().update(cx, |git, cx| git.refresh(cx)));
    }

    pub fn reload_editors(&mut self, paths: Option<&HashSet<PathBuf>>, cx: &mut Context<Self>) {
        for item in self.all_items() {
            if let Item::Image(view) = item {
                view.update(cx, |view, cx| view.refresh(cx));
            }
        }
        for editor in self.editors() {
            let hit = match (paths, &editor.read(cx).path) {
                (None, _) => true,
                (Some(paths), Some(path)) => paths.contains(path),
                _ => false,
            };
            if hit {
                let before = editor.read(cx).buffer.version;
                editor.update(cx, |editor, cx| editor.reload(cx));
                let (path, version, text) = {
                    let editor = editor.read(cx);
                    (
                        editor.path.clone(),
                        editor.buffer.version,
                        editor.buffer.rope.to_string(),
                    )
                };
                if let Some(path) = path.filter(|_| version != before) {
                    self.pilot_learn(&path, &text);
                }
            }
        }
    }

    pub fn refresh_files(&mut self, cx: &mut Context<Self>) {
        self.explorer
            .update(cx, |explorer, cx| explorer.refresh(cx));
        for root in self
            .folders
            .iter()
            .filter(|folder| !folder.watched)
            .map(|folder| folder.root.clone())
            .collect::<Vec<_>>()
        {
            self.index(&root, cx);
        }
        self.find_runs(cx);
    }

    pub fn init_repository(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.near_root() else {
            return;
        };
        match git::run(&root, &["init"]) {
            Ok(_) => self
                .git
                .update(cx, |git, cx| git.discover(root.to_path_buf(), cx)),
            Err(error) => self.toast(error, true, cx),
        }
    }

    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        for editor in self.editors() {
            let moved = editor.read(cx).path.as_ref().and_then(|path| {
                path.strip_prefix(from).ok().map(|rest| {
                    if rest.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(rest)
                    }
                })
            });
            if let Some(path) = moved {
                self.drop_draft(&editor, cx);
                editor.update(cx, |editor, cx| editor.set_path(path, cx));
                self.hold_draft(&editor, cx);
            }
        }
        self.shared = None;
        self.refresh_files(cx);
    }

    fn editors(&self) -> Vec<Entity<Editor>> {
        self.all_items()
            .filter_map(|item| match item {
                Item::Editor(editor) => Some(editor.clone()),
                _ => None,
            })
            .collect()
    }

    fn peeks(&self, cx: &App) -> Vec<Entity<Editor>> {
        let peek = |editor: &Entity<Editor>| Some(editor.read(cx).peek.as_ref()?.view.clone());
        self.editors().iter().filter_map(peek).collect()
    }

    pub fn editor_for(&self, path: &Path, cx: &App) -> Option<Entity<Editor>> {
        self.editors()
            .into_iter()
            .find(|editor| editor.read(cx).path.as_deref() == Some(path))
    }

    pub fn active_editor(&self) -> Option<Entity<Editor>> {
        match self.items.get(self.active) {
            Some(Item::Editor(editor)) => Some(editor.clone()),
            _ => None,
        }
    }

    pub fn text_of(&self, path: &Path, cx: &App) -> Option<String> {
        self.editor_for(path, cx)
            .map(|editor| editor.read(cx).buffer.rope.to_string())
    }

    pub fn write_open(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.editor_for(path, cx) else {
            return false;
        };
        editor.update(cx, |editor, cx| {
            editor.buffer.replace_all(text);
            editor.edited(cx);
            editor.write(cx);
        });
        self.pilot_learn(path, text);
        true
    }

    pub fn go_to(&mut self, target: Option<Target>, cx: &mut Context<Self>) {
        if let (Some(editor), Some(target)) = (self.active_editor(), target) {
            editor.update(cx, |editor, cx| editor.set_form(false, cx));
            editor.update(cx, |editor, cx| match target {
                Target::Line(line, column) => editor.go_to_line(line, column, cx),
                Target::Range(range) => {
                    let start = editor.buffer.from_lsp(&range["start"]);
                    editor.go_to(start..start, cx);
                }
            });
        }
    }

    fn spot(&self, cx: &App) -> Option<(PathBuf, usize, usize)> {
        let editor = self.active_editor()?;
        let editor = editor.read(cx);
        let (line, column) = editor.position();
        Some((editor.path.clone()?, line, column))
    }

    fn note(&mut self, cx: &App) {
        self.keep(self.spot(cx));
    }

    pub fn show_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_chat(cx);
        self.open(path, None, window, cx);
    }

    pub fn leave_chat(&self, cx: &mut Context<Self>) {
        self.talker().update(cx, |agent, _| agent.zoomed = false);
    }

    pub fn open(
        &mut self,
        path: PathBuf,
        target: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.note(cx);
        let path = crate::os::real(&path).unwrap_or(path);
        self.work_at(&path, window, cx);
        let found = self
            .items
            .iter()
            .position(|item| item.path(cx).as_ref() == Some(&path));
        if let Some(ix) = found {
            self.activate(ix, window, cx);
            self.go_to(target, cx);
            return;
        }
        if path.is_file() {
            let recent = path.to_string_lossy().into_owned();
            settings::update_state(|state| {
                let mut files = state["recent_files"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                files.retain(|one| *one != recent);
                files.insert(0, json!(recent));
                files.truncate(50);
                state["recent_files"] = json!(files);
            });
        }
        let image = path.extension().is_some_and(|extension| {
            image_view::KINDS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        if image {
            let view = cx.new(|cx| ImageView::new(path, cx));
            self.subscriptions
                .insert(view.entity_id(), cx.observe(&view, |_, _, cx| cx.notify()));
            self.add(Item::Image(view), window, cx);
            return;
        }
        if target.is_none() && is_log(&path) && path.is_file() && settings::flag("log_view", cx) {
            let root = self.root.clone();
            let view = cx.new(|cx| LogView::new(path, root, cx));
            self.add(Item::Log(view), window, cx);
            return;
        }
        self.open_text(path, target, window, cx);
    }

    fn build_editor(&self, path: PathBuf, text: &str, cx: &mut Context<Self>) -> Entity<Editor> {
        let (lsp, git) = self
            .parts_of(&path)
            .map_or((self.lsp.clone(), self.git.clone()), |(lsp, git)| {
                (Some(lsp), git)
            });
        let editor = cx.new(|cx| Editor::new(Some(path), text, lsp, git, cx));
        forms::attach(&editor, cx);
        preview::attach(&editor, cx);
        conflicts::attach(&editor, cx);
        debug::attach(&editor, &self.debugger, cx);
        tests::attach(&editor, &self.tests, cx);
        editor
    }

    fn open_text(
        &mut self,
        path: PathBuf,
        target: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(text)) if !text.contains('\0') => text,
            Ok(_) => return self.toast(format!("{name} is not a UTF-8 text file"), true, cx),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return self.toast(format!("{name}: {error}"), true, cx),
        };
        if path == settings::settings_path() {
            let names = schema::names(self.root.as_deref(), cx);
            schema::build(&names, false);
            let work = git::query(cx, move || schema::build(&names, true));
            cx.spawn(async move |this, cx| {
                work.await;
                this.update(cx, |this, cx| {
                    this.lsp.as_ref().map(|lsp| lsp.read(cx).teach_settings(cx))
                })
                .ok();
            })
            .detach();
        }
        self.pilot_learn(&path, &text);
        let editor = self.build_editor(path, &text, cx);
        self.add_editor(editor, window, cx);
        let twin = self.twin_of(&self.active_editor(), cx);
        if let (Some(twin), Some(editor)) = (twin, self.active_editor()) {
            editor.update(cx, |editor, cx| editor.copy_from(&twin, cx));
        }
        self.go_to(target, cx);
    }

    fn toggle_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.items.get(self.active).cloned() {
            Some(Item::Editor(editor)) if editor.read(cx).form.is_some() => {
                let on = !editor.read(cx).show_form;
                editor.update(cx, |editor, cx| editor.set_form(on, cx));
                window.focus(&editor.focus_handle(cx));
            }
            Some(Item::Log(view)) => {
                let path = view.read(cx).path.clone();
                self.items.remove(self.active);
                self.pinned -= (self.active < self.pinned) as usize;
                self.active = self.active.saturating_sub(1);
                self.open_text(path, None, window, cx);
            }
            Some(Item::Editor(editor)) if !editor.read(cx).buffer.is_dirty() => {
                let Some(path) = editor.read(cx).path.clone().filter(|path| is_log(path)) else {
                    return;
                };
                self.remove(self.active, window, cx);
                let root = self.root.clone();
                let view = cx.new(|cx| LogView::new(path, root, cx));
                self.add(Item::Log(view), window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn open_view(
        &mut self,
        path: PathBuf,
        form: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open(path, None, window, cx);
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.set_form(form, cx));
            window.focus(&editor.focus_handle(cx));
        }
        cx.notify();
    }

    pub fn open_scratch(
        &mut self,
        text: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(None, text, None, self.git.clone(), cx);
            editor.set_language(Lang::for_path(name.as_ref()), cx);
            editor.suggests = false;
            editor
        });
        self.add_editor(editor, window, cx);
    }

    pub fn insert_in_editor(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.recent.iter().find_map(|path| {
            self.items.iter().position(|item| {
                matches!(item, Item::Editor(_)) && item.path(cx).as_ref() == Some(path)
            })
        });
        let Some(ix) = last.or_else(|| {
            self.items
                .iter()
                .rposition(|item| matches!(item, Item::Editor(_)))
        }) else {
            return self.open_scratch(text, "a.txt", window, cx);
        };
        self.activate(ix, window, cx);
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.insert(text, cx));
        }
    }

    pub fn send_request(
        &mut self,
        request: api::Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_request(request, window, cx);
        if let Some(Item::Api(view)) = self.items.get(self.active) {
            view.clone().update(cx, |view, cx| view.send(cx));
        }
    }

    pub fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.items.get(self.active)?.path(cx)
    }

    pub fn active_actions(&self, cx: &App) -> Option<Vec<actions::FileAction>> {
        let path = self.active_path(cx)?;
        let root = self
            .root
            .as_deref()
            .filter(|root| path.starts_with(root))
            .or(path.parent())?;
        Some(actions::for_file(&path, root, cx))
    }

    pub fn has_project(&self) -> bool {
        !self.folders.is_empty()
    }

    pub fn open_report(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.items.iter();
        if let Some(ix) = items.position(|item| matches!(item, Item::Report(_))) {
            if !fresh {
                return self.activate(ix, window, cx);
            }
            self.remove(ix, window, cx);
        }
        let projects = self.folders.iter().zip(self.labels());
        let projects = projects
            .map(|(folder, name)| report::Project {
                name,
                root: folder.root.to_path_buf(),
                web: folder.shown_git().read(cx).web.clone(),
            })
            .collect();
        let git = self.git.clone();
        let view = cx.new(|cx| ReportView::new(projects, git, cx));
        self.add(Item::Report(view.clone()), window, cx);
        view.update(cx, |view, cx| view.make(cx));
    }

    pub fn open_toolbox(
        &mut self,
        tool: Option<toolbox::Tool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self
            .active_editor()
            .and_then(|editor| editor.read(cx).selected_text());
        match self
            .items
            .iter()
            .position(|item| matches!(item, Item::Toolbox(_)))
        {
            Some(ix) => self.activate(ix, window, cx),
            None => {
                let view = cx.new(ToolboxView::new);
                self.add(Item::Toolbox(view), window, cx);
            }
        }
        if let (Some(Item::Toolbox(view)), Some(tool)) = (self.items.get(self.active), tool) {
            view.clone()
                .update(cx, |view, cx| view.open(tool, text, window, cx));
        }
    }

    pub fn open_themes(&mut self, catalog: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .items
            .iter()
            .position(|item| matches!(item, Item::Themes(_)))
        {
            Some(ix) => self.activate(ix, window, cx),
            None => {
                let view = cx.new(|cx| {
                    ThemesView::new(self.root.as_ref().map(|root| root.to_path_buf()), cx)
                });
                self.add(Item::Themes(view), window, cx);
            }
        }
        if let (Some(Item::Themes(view)), true) = (self.items.get(self.active), catalog) {
            view.clone().update(cx, |view, cx| view.browse(cx));
        }
    }

    pub fn open_icons(&mut self, catalog: bool, window: &mut Window, cx: &mut Context<Self>) {
        let known = |item: &Item| matches!(item, Item::Icons(_));
        match self.items.iter().position(known) {
            Some(ix) => self.activate(ix, window, cx),
            None => {
                let view = cx.new(IconsView::new);
                self.add(Item::Icons(view), window, cx);
            }
        }
        if let (Some(Item::Icons(view)), true) = (self.items.get(self.active), catalog) {
            view.clone().update(cx, |view, cx| view.browse(cx));
        }
    }

    pub fn open_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = |item: &Item| matches!(item, Item::Agents(_));
        match self.items.iter().position(known) {
            Some(ix) => self.activate(ix, window, cx),
            None => {
                let view = cx.new(|cx| CatalogView::new(window, cx));
                self.add(Item::Agents(view), window, cx);
            }
        }
    }

    pub fn open_import(
        &mut self,
        pasted: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let known = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Import(_)));
        match known {
            Some(ix) if pasted.is_none() => return self.activate(ix, window, cx),
            Some(ix) => self.remove(ix, window, cx),
            None => {}
        }
        let (lsp, root) = (
            self.lsp.clone(),
            self.root.as_ref().map(|root| root.to_path_buf()),
        );
        let view = cx.new(|cx| ImportView::new(lsp, root, cx));
        self.add(Item::Import(view.clone()), window, cx);
        if let Some(pasted) = pasted {
            window.defer(cx, move |window, cx| {
                view.update(cx, |view, cx| view.adopt(pasted, window, cx))
            });
        }
    }

    pub fn open_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .items
            .iter()
            .position(|item| matches!(item, Item::Store(_)))
        {
            Some(ix) => self.activate(ix, window, cx),
            None => {
                let (lsp, files) = (self.lsp.clone(), self.file_list());
                let view = cx.new(|cx| StoreView::new(lsp, &files, cx));
                self.add(Item::Store(view), window, cx);
            }
        }
    }

    pub fn press(&mut self, key: &gpui::Keystroke) -> bool {
        let fresh = self.pressed.as_ref() != Some(key);
        self.pressed = Some(key.clone());
        fresh
    }

    pub fn start_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tour = cx.new(Onboarding::new);
        let subscription = cx.subscribe_in(
            &tour,
            window,
            |this, tour, event: &TourEvent, window, cx| {
                let TourEvent::Finished { open_folder } = event;
                this.jobs = tour.read(cx).jobs();
                this.tour = None;
                this.right &= settings::flag("ai", cx);
                this.refocus(window, cx);
                if *open_folder {
                    this.pick_paths(true, Self::enter, window, cx);
                }
                cx.notify();
            },
        );
        self.subscriptions.insert(tour.entity_id(), subscription);
        window.focus(&tour.focus_handle(cx));
        self.tour = Some(tour);
        cx.notify();
    }

    pub fn search_for(
        &mut self,
        text: &str,
        include: &str,
        regex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search
            .update(cx, |search, cx| search.look_for(text, include, regex, cx));
        self.reveal_panel(Panel::Search, window, cx);
    }

    fn view_choice(item: &Item, cx: &App) -> Option<(&'static str, bool)> {
        match item {
            Item::Log(_) => Some(("List", true)),
            Item::Editor(editor) => {
                let editor = editor.read(cx);
                let log = editor.path.as_ref().is_some_and(|path| is_log(path));
                (editor.form.is_some() || log).then_some((
                    if log {
                        "List"
                    } else {
                        editor.form.as_ref().map_or("Form", |form| form.name)
                    },
                    editor.show_form,
                ))
            }
            _ => None,
        }
    }

    pub fn draft_for_agent(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.right {
            self.toggle_agent(window, cx);
        }
        self.mate = None;
        self.agent
            .update(cx, |agent, cx| agent.draft(text, window, cx));
    }

    pub fn open_request(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.items.iter().position(|item| matches!(item, Item::Api(view) if view.read(cx).request_id() == id && view.read(cx).store == self.api));
        if let Some(ix) = found {
            self.activate(ix, window, cx);
            return;
        }
        let (store, git) = (self.api.clone(), self.git.clone());
        if !store.read(cx).has(id) {
            return;
        }
        let view = cx.new(|cx| RequestView::new(store, id, git, cx));
        self.add(Item::Api(view), window, cx);
    }

    pub fn new_request(
        &mut self,
        request: api::Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.api.update(cx, |api, cx| api.add(request, cx));
        self.open_request(id, window, cx);
    }

    pub fn import_curl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let copied = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| text.trim_start().starts_with("curl "))
            .unwrap_or_default();
        self.ask(
            "Paste a cURL command",
            &copied,
            window,
            cx,
            |text, this, window, cx| match api::from_curl(&text) {
                Some(request) => this.new_request(request, window, cx),
                None => this.toast("That is not a cURL command", true, cx),
            },
        );
    }

    fn editor_event(
        &mut self,
        editor: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorEvent::Mirrored => {}
            EditorEvent::Changed => {
                conflicts::attach(editor, cx);
                self.mirror(editor, cx);
                self.pilot_typed(editor, window, cx);
                self.hold_draft(editor, cx);
                if settings::text("auto_save", cx) == "After a delay" {
                    let (id, editor) = (editor.entity_id(), editor.downgrade());
                    let task = cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        editor.update(cx, |editor, cx| editor.autosave(cx)).ok();
                    });
                    self.autosaves.insert(id, task);
                }
                cx.notify()
            }
            EditorEvent::Saved => {
                self.mirror(editor, cx);
                self.pilot_saved(editor, window, cx);
                self.drop_draft(editor, cx);
                self.find_runs(cx);
                if let Some(path) = editor.read(cx).path.clone() {
                    self.tests.update(cx, |tests, cx| tests.saved(&path, cx));
                }
                editor
                    .read(cx)
                    .git
                    .clone()
                    .update(cx, |git, cx| git.refresh(cx));
                if editor.read(cx).path.as_ref() == Some(&settings::settings_path()) {
                    let pasted = settings::parse(&editor.read(cx).buffer.rope.to_string())
                        .ok()
                        .filter(vscode::is_foreign);
                    if pasted.is_some() {
                        self.open_import(pasted, window, cx);
                    } else if let Some(issue) = settings::load(cx) {
                        self.toast(issue, true, cx);
                    }
                }
                cx.notify();
            }
            EditorEvent::Open(path, range) => {
                self.open(path.clone(), range.clone().map(Target::Range), window, cx)
            }
            EditorEvent::Jumped((line, column)) => {
                let spot = editor
                    .read(cx)
                    .path
                    .clone()
                    .map(|path| (path, *line, *column));
                self.keep(spot)
            }
            EditorEvent::Order(order) => self.vim_order(order.clone(), window, cx),
            EditorEvent::Message(text) => self.toast(text.clone(), false, cx),
            EditorEvent::Edit(edit) => self.apply_edit(edit, window, cx),
            EditorEvent::Rename(old) => {
                let editor = editor.clone();
                self.ask(
                    "New name of the symbol",
                    old,
                    window,
                    cx,
                    move |name, _, _, cx| {
                        editor.update(cx, |editor, cx| editor.rename(&name, cx));
                    },
                );
            }
            EditorEvent::Fix(action, rpc) => {
                self.run_code_action(action.clone(), rpc.clone(), window, cx)
            }
            EditorEvent::AskAgent(text, send) => {
                if !*send {
                    return self.draft_for_agent(text.clone(), window, cx);
                }
                self.ask_agent(text.clone(), window, cx)
            }
            EditorEvent::Formatters => self.pick_formatter(editor.clone(), window, cx),
            EditorEvent::Locations {
                title,
                word,
                found,
                defined,
            } => {
                let title = (title.clone(), word.clone());
                self.show_places(title, found.clone(), defined.clone(), window, cx)
            }
            EditorEvent::Peek { title, at, found } => {
                self.show_peek(editor, (title.clone(), *at), found, window, cx)
            }
            EditorEvent::Unpeeked(view) => self.add_editor(view.clone(), window, cx),
            EditorEvent::Actions(found) => {
                let position = caret_point(editor, cx);
                let found = found.clone();
                let weak = cx.weak_entity();
                ui::deploy_context_menu(position, window, cx, move |menu, _, _| {
                    found
                        .into_iter()
                        .take(20)
                        .fold(menu, |menu, (title, action, provider)| {
                            let weak = weak.clone();
                            menu.entry(title, Some(IconName::Lightbulb), move |window, cx| {
                                let (action, rpc) = (action.clone(), provider.1.clone());
                                weak.update(cx, |this, cx| {
                                    this.run_code_action(action, rpc, window, cx)
                                })
                                .ok();
                            })
                        })
                });
            }
        }
    }

    pub fn run_code_action(
        &mut self,
        action: Value,
        rpc: crate::language::rpc::Rpc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let action = if action["edit"].is_null() && action["command"].is_null() {
                rpc.request("codeAction/resolve", action.clone())
                    .await
                    .unwrap_or(action)
            } else {
                action
            };
            if action["edit"].is_object() {
                this.update_in(cx, |this, window, cx| {
                    this.apply_edit(&action["edit"], window, cx)
                })
                .ok();
            }
            let command = if action["command"].is_string() {
                &action
            } else {
                &action["command"]
            };
            if command["command"].is_string() {
                let params =
                    json!({ "command": command["command"], "arguments": command["arguments"] });
                if let Err(error) = rpc.request("workspace/executeCommand", params).await {
                    this.update(cx, |this, cx| this.toast(error, true, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn apply_edit(&mut self, edit: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.helped.is_some() {
            let done = self.apply_saved(edit, cx).unwrap_or_else(|error| error);
            self.helped
                .iter_mut()
                .for_each(|all| all.push(done.clone()));
            return;
        }
        let files = assist::files_of(edit);
        let before = self.active_editor();
        let count = files.len();
        for (path, edits) in files {
            if self.editor_for(&path, cx).is_none() {
                self.open(path.clone(), None, window, cx);
            }
            if let Some(editor) = self.editor_for(&path, cx) {
                editor.update(cx, |editor, cx| editor.apply_edits(&edits, cx));
            }
        }
        if let Some(before) = before
            && let Some(ix) = self
                .items
                .iter()
                .position(|item| matches!(item, Item::Editor(editor) if *editor == before))
        {
            self.activate(ix, window, cx);
        }
        if count > 1 {
            self.toast(
                format!("{count} files edited, review and save them"),
                false,
                cx,
            );
        }
    }

    pub fn toast(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast {
            id,
            text: text.into(),
            error,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        cx.notify();
        let delay = Duration::from_secs(if error { 9 } else { 3 });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn add_to_agent(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.right {
            self.toggle_agent(window, cx);
        }
        self.agent.update(cx, |agent, cx| agent.add_file(path, cx));
        window.focus(&self.agent.focus_handle(cx));
    }

    pub fn enter(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = crate::os::real(&root).unwrap_or(root);
        if self.root.is_none() {
            self.open_root(root, window, cx);
        } else if self.has_root(&root) {
            self.turn_to(&root, window, cx);
        } else if settings::text("open_project", cx) == "New window" {
            cx.defer(move |cx| crate::open_window(Some(root), cx));
        } else {
            self.switch(Some(root), window, cx);
        }
    }

    fn install_server(&mut self, cx: &mut Context<Self>) {
        let lang = self
            .active_editor()
            .map(|editor| editor.read(cx).buffer.lang);
        if let (Some(lsp), Some(lang)) = (&self.lsp, lang) {
            let missing = lsp.read(cx).missing(lang);
            match missing {
                Some(def) => lsp.update(cx, |lsp, cx| lsp.install(def, cx)),
                None => self.toast("Every server for this language is installed", false, cx),
            }
        }
    }

    pub fn open_diff(
        &mut self,
        path: PathBuf,
        note: &str,
        left: Side,
        right: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.items.iter().position(|item| match item {
            Item::Diff(view) => {
                let view = view.read(cx);
                view.path == path && view.left == left && view.right == right
            }
            _ => false,
        });
        if let Some(ix) = found {
            self.activate(ix, window, cx);
            return;
        }
        self.work_at(&path, window, cx);
        let root = self
            .git
            .read(cx)
            .root
            .clone()
            .or(self.root.clone())
            .unwrap_or(Path::new("/").into());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title = format!("{name} ({note})");
        let git = self.git.clone();
        let view = cx.new(|cx| DiffView::new(title, path, root, left, right, &git, cx));
        self.add(Item::Diff(view), window, cx);
    }

    pub fn open_pull(
        &mut self,
        view: Entity<PullView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = self.items.iter();
        match items.position(|item| matches!(item, Item::Pull(open) if *open == view)) {
            Some(ix) => self.activate(ix, window, cx),
            None => self.add(Item::Pull(view), window, cx),
        }
    }

    pub fn open_ticket(
        &mut self,
        view: Entity<TicketView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = view.read(cx).ticket.url.clone();
        let mut items = self.items.iter();
        match items
            .position(|item| matches!(item, Item::Ticket(open) if open.read(cx).ticket.url == id))
        {
            Some(ix) => self.activate(ix, window, cx),
            None => self.add(Item::Ticket(view), window, cx),
        }
    }

    pub fn new_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.items.iter();
        if let Some(ix) = items.position(|item| matches!(item, Item::NewTicket(_))) {
            return self.activate(ix, window, cx);
        }
        let sources = self.tickets.read(cx).sources(cx);
        if sources.is_empty() {
            return self.show_panel(Panel::Tickets, window, cx);
        }
        let git = self.git.clone();
        let view = cx.new(|cx| NewTicket::new(git, sources, cx));
        cx.subscribe_in(&view, window, |this, view, made: &Made, window, cx| {
            let mut items = this.items.iter();
            let open = items.position(|item| matches!(item, Item::NewTicket(one) if one == view));
            if let Some(ix) = open {
                this.remove(ix, window, cx);
            }
            if let Some(issue) = &made.1 {
                let text = format!("Created, but it could not be assigned to you: {issue}");
                this.toast(text, true, cx);
            }
            this.tickets.update(cx, |tickets, cx| {
                tickets.open(made.0.clone(), window, cx);
                tickets.refresh(cx);
            });
        })
        .detach();
        self.add(Item::NewTicket(view), window, cx);
    }

    pub fn show_pulls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_panel(Panel::Pulls, window, cx);
    }

    pub fn open_review(
        &mut self,
        path: PathBuf,
        left: Side,
        right: Side,
        (pull, name): (Entity<PullView>, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = format!("#{}", pull.read(cx).number);
        self.open_diff(path, &note, left, right, window, cx);
        if let Some(Item::Diff(view)) = self.items.get(self.active) {
            view.update(cx, |view, cx| view.review(pull, name, cx));
        }
    }

    pub fn open_film(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self.active_editor().and_then(|editor| {
            let editor = editor.read(cx);
            let text = editor.buffer.rope.to_string();
            Some((editor.path.clone()?, text, editor.git.clone()))
        });
        let Some((path, text, git)) = opened else {
            return self.toast("Open a file first", false, cx);
        };
        let mut items = self.items.iter();
        if let Some(ix) =
            items.position(|item| matches!(item, Item::Film(view) if view.read(cx).path == path))
        {
            self.remove(ix, window, cx);
        }
        let view = cx.new(|cx| FilmView::new(path, text, git, cx));
        self.add(Item::Film(view), window, cx);
    }

    pub fn open_graph(
        &mut self,
        file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = &file {
            self.work_at(file, window, cx);
        }
        let found = self.items.iter().position(|item| matches!(item, Item::Graph(view) if view.read(cx).file == file && view.read(cx).git == self.git));
        if let Some(ix) = found {
            self.activate(ix, window, cx);
            return;
        }
        let git = self.git.clone();
        let view = cx.new(|cx| GitGraph::new(git, file, cx));
        self.add(Item::Graph(view), window, cx);
    }

    pub fn open_settings_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = settings::settings_path();
        if !path.exists()
            && let Err(error) = settings::write_json(&path, &json!({}))
        {
            self.toast(error.to_string(), true, cx);
            return;
        }
        self.open_view(path, false, window, cx);
    }

    pub fn show_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if let Some(Item::Settings(view)) = self.items.get(self.active) {
            view.clone().update(cx, |view, cx| view.show(section, cx));
        }
    }

    fn assign(&mut self, button: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(Section::Commands, window, cx);
        if let Some(Item::Settings(view)) = self.items.get(self.active) {
            let commands = view.read(cx).commands.clone();
            commands.update(cx, |view, cx| view.assign(button, window, cx));
        }
    }

    pub fn show_tools(&mut self, lint: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Section::Servers, if lint { 2 } else { 1 }, window, cx);
    }

    pub fn show_page(
        &mut self,
        section: Section,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_settings(section, window, cx);
        if let Some(Item::Settings(view)) = self.items.get(self.active) {
            view.clone().update(cx, |view, _| view.page = page);
        }
    }

    pub fn configure_server(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(Section::Servers, window, cx);
        if let Some(Item::Settings(view)) = self.items.get(self.active) {
            view.clone().update(cx, |view, cx| view.configure(name, cx));
        }
    }

    pub fn reveal_commit(
        &mut self,
        hash: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_graph(None, window, cx);
        if let Some(Item::Graph(graph)) = self.items.get(self.active) {
            graph.clone().update(cx, |graph, cx| graph.reveal(hash, cx));
        }
    }

    pub fn show_source_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_panel(Panel::Git, window, cx);
    }

    pub fn diff_with_head(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.work_at(&path, window, cx);
        if let Some(relative) = self.git.read(cx).relative(&path) {
            let left = Side::Object(format!("HEAD:{relative}"));
            self.open_diff(path.clone(), "HEAD", left, Side::Disk(path), window, cx);
        } else {
            self.open(path, None, window, cx);
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Settings(_)))
        {
            self.activate(ix, window, cx);
            return;
        }
        let (lsp, agent) = (self.lsp.clone(), self.agent.clone());
        let view = cx.new(|cx| {
            SettingsView::new(self.root.as_deref().map(Path::to_path_buf), lsp, agent, cx)
        });
        self.add(Item::Settings(view), window, cx);
    }
}

fn width(key: &str, cx: &App) -> Pixels {
    px(settings::get(key, cx)
        .as_f64()
        .or(settings::default(key).as_f64())
        .unwrap_or(280.)
        .clamp(180., 900.) as f32)
}

fn swap_side(key: &str, cx: &mut App) {
    let side = if settings::text(key, cx) == "Right" {
        "Left"
    } else {
        "Right"
    };
    settings::set(key, json!(side), cx);
}

fn symbol_icon(function: bool) -> IconName {
    if function {
        IconName::Function
    } else {
        IconName::Braces
    }
}

fn move_terminal(menu: ContextMenu, cx: &App) -> ContextMenu {
    let beside = settings::text("terminal_side", cx) == "Right";
    menu.entry(
        if beside {
            "Move the terminal to the bottom"
        } else {
            "Move the terminal to the right"
        },
        Some(IconName::ArrowLeftRight),
        move |_, cx| {
            settings::set(
                "terminal_side",
                json!(if beside { "Bottom" } else { "Right" }),
                cx,
            )
        },
    )
}

fn layout_menu(menu: ContextMenu, _: &mut Window, cx: &mut Context<ContextMenu>) -> ContextMenu {
    let menu = move_terminal(menu, cx);
    let other = |key: &str| {
        if settings::text(key, cx) == "Right" {
            "left"
        } else {
            "right"
        }
    };
    let bar = if settings::flag("activity_bar", cx) {
        "Hide the activity bar"
    } else {
        "Show the activity bar"
    };
    let (sidebar, agent) = (other("sidebar_side"), other("agent_side"));
    menu.action(
        format!("Move the sidebar to the {sidebar}"),
        Some(IconName::ArrowLeftRight),
        Box::new(MoveSidebar),
    )
    .action(
        format!("Move the agent to the {agent}"),
        Some(IconName::ArrowLeftRight),
        Box::new(MoveAgent),
    )
    .action(bar, Some(IconName::Columns), Box::new(ToggleActivityBar))
    .separator()
    .action(
        "Layout settings",
        Some(IconName::Settings),
        Box::new(LayoutSettings),
    )
    .action(
        "Reset the layout",
        Some(IconName::RotateCcw),
        Box::new(ResetLayout),
    )
}

fn folder_menu(menu: ContextMenu, folder: &Path) -> ContextMenu {
    let mut entries: Vec<(bool, String, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            (
                !entry.path().is_dir(),
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .filter(|(_, name, _)| name != ".git")
        .collect();
    entries.sort_by_key(|(file, name, _)| (*file, name.to_lowercase()));
    entries
        .into_iter()
        .take(300)
        .fold(menu, |menu, (file, name, path)| {
            if file {
                menu.entry(name.clone(), Some(file_icon(&name).0), move |window, cx| {
                    let path = path.clone();
                    act(window, cx, move |this, window, cx| {
                        this.open(path, None, window, cx)
                    })
                })
            } else {
                menu.submenu(name, Some(IconName::Folder), move |menu, _, _| {
                    folder_menu(menu, &path)
                })
            }
        })
}

fn flatten_symbols(items: &[Value], parent: &str, out: &mut Vec<(String, String, Value)>) {
    for item in items {
        let name = item["name"].as_str().unwrap_or_default().to_string();
        let range = item
            .get("selectionRange")
            .or(item["location"].get("range"))
            .cloned()
            .unwrap_or_default();
        let parent = item["containerName"].as_str().unwrap_or(parent);
        out.push((name.clone(), parent.to_string(), range));
        if let Some(children) = item["children"].as_array() {
            flatten_symbols(children, &name, out);
        }
    }
}

impl Workspace {
    fn commands(&self, cx: &App) -> Vec<Entry> {
        let mut out = commands::entries(self.root.as_deref(), cx);
        out.extend(self.built_in(cx));
        out
    }

    fn built_in(&self, cx: &App) -> Vec<Entry> {
        let mut out = match (self.active_path(cx), self.root.as_deref()) {
            (Some(path), Some(root)) => actions::palette_entries(&path, root, cx),
            _ => Vec::new(),
        };
        out.extend(list_commands(cx));
        out.extend(self.server_entries(cx));
        out.extend(toolbox::TOOLS.iter().map(|(tool, name, icon, _)| {
            let tool = *tool;
            Entry::new(
                *icon,
                format!("Toolbox: {name}"),
                "",
                move |this, window, cx| this.open_toolbox(Some(tool), window, cx),
            )
        }));
        out.push(Entry::new(
            IconName::Server,
            "Open a folder over SSH or in a container…",
            "The programs run there",
            |this, window, cx| this.pick_remote(window, cx),
        ));
        out.push(Entry::new(
            IconName::Link,
            "Follow a route to the database…",
            "Which code and tables a request uses",
            |this, window, cx| this.trace_route(None, window, cx),
        ));
        out.extend(cryo::entries());
        if let Some(root) = self.root.clone().filter(|_| docker::enabled(cx)) {
            let has = docker::dev_container(&root).is_some();
            if has {
                for (title, step) in [
                    ("Dev Container: Open", "open"),
                    ("Dev Container: Rebuild", "rebuild"),
                    ("Dev Container: New terminal in it", "shell"),
                ] {
                    let root = root.to_path_buf();
                    out.push(Entry::new(
                        IconName::Layers,
                        title,
                        "",
                        move |this, window, cx| {
                            this.run_in_terminal(
                                Some("Dev container".into()),
                                docker::dev_command(step),
                                Some(root.clone()),
                                window,
                                cx,
                            )
                        },
                    ));
                }
            } else {
                out.push(Entry::new(
                    IconName::Layers,
                    "Dev Container: Add one to this project",
                    "",
                    move |this, window, cx| match docker::create_dev_container(&root) {
                        Ok(path) => this.open(path, None, window, cx),
                        Err(error) => this.toast(error, true, cx),
                    },
                ));
            }
        }
        if !settings::flag("ai", cx) {
            out.retain(|entry| !entry.title.to_lowercase().contains("agent"));
        }
        out
    }
}

fn every(count: usize) -> String {
    if count == 2 {
        "Close both".into()
    } else {
        format!("Close all {count} projects")
    }
}

fn list_commands(cx: &App) -> Vec<Entry> {
    macro_rules! list {
        ($($title:literal, $icon:ident, $action:expr;)*) => {
            vec![$({
                let mut entry = Entry::new(IconName::$icon, $title, "", |_, window, cx| window.dispatch_action(Box::new($action), cx));
                entry.key = ui::action_key(&$action, cx);
                entry
            }),*]
        };
    }
    list![
        "Run: Start the project or this file", Play, RunProject;
        "Run: Build the project", Hammer, BuildProject;
        "Run: Debug the project or this file", Bug, DebugProject;
        "Run: Change what Run does", Settings, ChangeRun;
        "Run: Change what Build does", Settings, ChangeBuild;
        "Test: Show the tests", Flask, ShowTests;
        "Test: Run every test", Play, RunAllTests;
        "Test: Run the test at the cursor", Play, RunNearestTest;
        "Test: Run the tests in this file", Play, RunFileTests;
        "Test: Run the failed tests", Refresh, RunFailedTests;
        "Test: Repeat the last run", Refresh, RepeatTests;
        "Test: Run every test with coverage", Gauge, CoverTests;
        "Test: Debug the test at the cursor", Bug, DebugNearestTest;
        "Test: Stop", Stop, StopTests;
        "Debug: Show the debugger", Bug, ShowDebugger;
        "Debug: Add or remove a breakpoint", Stop, ToggleBreakpoint;
        "Debug: Stop here only when…", Filter, EditBreakpoint;
        "Debug: Step over", StepOver, StepOver;
        "Debug: Step into", StepInto, StepInto;
        "Debug: Step out", StepOut, StepOut;
        "Debug: Run to the cursor", Play, RunToCursor;
        "Debug: Restart", Refresh, RestartDebugger;
        "Debug: Stop", Stop, StopDebugger;
        "Vim mode: Turn on or off", Keyboard, ToggleVim;
        "Vim: Every key and command", HelpCircle, VimHelp;
        "Focus mode", Eye, ToggleFocusMode;
        "Go to file", Search, OpenFiles;
        "Go to line", Hash, GoToLine;
        "Go to symbol in file", Function, GoToSymbol;
        "Go to symbol in the project", Function, GoToProjectSymbol;
        "Show what calls this", ListTree, editor::ShowCallers;
        "Show what this calls", ListTree, editor::ShowCalls;
        "Toggle inlay hints", Type, ToggleInlayHints;
        "Toggle references next to functions", ListTree, ToggleLenses;
        "Go to definition", ArrowUpRight, editor::GoToDefinition;
        "Peek definition", Eye, editor::PeekDefinition;
        "Peek references", Eye, editor::PeekReferences;
        "Find references", ListTree, editor::FindReferences;
        "Next result", ArrowDown, NextResult;
        "Previous result", ArrowUp, PreviousResult;
        "Go to matching bracket", Braces, editor::GoToBracket;
        "Search in files", Search, ShowSearch;
        "Edit the search results together", Pencil, EditResults;
        "Search and replace by structure", Search, SearchShape;
        "Find in file", Search, editor::Find;
        "Replace in file", Pencil, editor::Replace;
        "Rename symbol", Pencil, editor::Rename;
        "Code actions", Lightbulb, editor::CodeActions;
        "Format document", Wand, editor::Format;
        "Toggle comment", Code, editor::ToggleComment;
        "Duplicate line", Copy, editor::DuplicateDown;
        "Delete line", Trash, editor::DeleteLine;
        "Select all occurrences", Type, editor::SelectAllMatches;
        "Fold", ChevronRight, editor::Fold;
        "Unfold", ChevronDown, editor::Unfold;
        "Toggle fold", ChevronDown, editor::ToggleFold;
        "Fold recursively", ChevronRight, editor::FoldRecursively;
        "Unfold recursively", ChevronDown, editor::UnfoldRecursively;
        "Fold all", ListTree, editor::FoldAll;
        "Unfold all", ListTree, editor::UnfoldAll;
        "Fold level 1", ListTree, editor::FoldLevel1;
        "Fold level 2", ListTree, editor::FoldLevel2;
        "Fold level 3", ListTree, editor::FoldLevel3;
        "Fold level 4", ListTree, editor::FoldLevel4;
        "Fold level 5", ListTree, editor::FoldLevel5;
        "Fold level 6", ListTree, editor::FoldLevel6;
        "Fold level 7", ListTree, editor::FoldLevel7;
        "New file", FilePlus, NewFile;
        "Open file", FileText, OpenFile;
        "Open folder", FolderOpen, OpenFolder;
        "Open recent project", History, OpenRecent;
        "Open recent file", Clock, OpenRecentFile;
        "Add another project to this window", FolderPlus, AddFolder;
        "Work in another project of this window", Folder, SwitchFolder;
        "Close project", Close, CloseProject;
        "Close the other windows", Close, CloseOtherWindows;
        "Local history: Compare with an older version", History, CompareVersion;
        "Local history: Go back to an older version", Undo, RestoreVersion;
        "Local history: Bring back a deleted file", FileText, RestoreDeleted;
        "Save", Save, Save;
        "Save as", Save, SaveAs;
        "Save all", Save, SaveAll;
        "Close tab", Close, CloseTab;
        "Close other tabs", Close, CloseOthers;
        "Close all tabs", Close, CloseAll;
        "Reopen closed tab", Undo, ReopenTab;
        "Split editor right", Columns2, SplitEditorRight;
        "Split editor down", PanelBottom, SplitEditorDown;
        "Next editor group", ArrowRight, NextGroup;
        "Previous editor group", ArrowLeft, PreviousGroup;
        "Move file to the next group", ArrowLeftRight, MoveToNextGroup;
        "Join editor groups", Maximize, JoinGroups;
        "Pin or unpin tab", Pin, PinTab;
        "Move tab left", ArrowLeft, MoveTabLeft;
        "Move tab right", ArrowRight, MoveTabRight;
        "Move tab to the start", ArrowLeft, MoveTabToStart;
        "Move tab to the end", ArrowRight, MoveTabToEnd;
        "Show explorer", Folder, ShowExplorer;
        "Reveal file in explorer", FolderOpen, RevealActive;
        "Toggle sidebar", PanelLeft, ToggleSidebar;
        "Toggle agent", Sparkles, ToggleAgent;
        "Start a parallel task with the agent", GitBranch, StartParallel;
        "Next agent task", GitBranch, NextTask;
        "Layout: Move sidebar to the other side", ArrowLeftRight, MoveSidebar;
        "Layout: Move agent to the other side", ArrowLeftRight, MoveAgent;
        "Layout: Toggle activity bar", Columns, ToggleActivityBar;
        "Layout: Settings", Settings, LayoutSettings;
        "Layout: Reset", RotateCcw, ResetLayout;
        "Agent in full width", Maximize2, ZoomAgent;
        "Ask agent about the selection", Sparkles, AskAgent;
        "Git: Source control", GitBranch, ShowGit;
        "Git: Graph", Workflow, OpenGraph;
        "Git: File history", History, FileHistory;
        "Git: Switch or create branch", GitBranch, SwitchBranch;
        "Git: Switch repository", Folder, SwitchRepository;
        "Git: Next repository with changes", ArrowRight, NextRepository;
        "Git: Commit", Check, Commit;
        "Git: Commit and push", Upload, CommitAndPush;
        "Git: Amend the last commit", Pencil, AmendCommit;
        "Git: Write the commit message with AI", Wand, WriteCommit;
        "Git: Split the changes into several commits with AI", Layers, SplitCommits;
        "Git: Push", ArrowUp, Push;
        "Git: Pull", ArrowDown, Pull;
        "Git: Fetch", Refresh, Fetch;
        "Git: Stage everything", Plus, StageAll;
        "Git: Unstage everything", Minus, UnstageAll;
        "Git: Stage this file", Plus, StageFile;
        "Git: Unstage this file", Minus, UnstageFile;
        "Git: Discard the changes of this file", Undo, DiscardFile;
        "Git: Stash changes", Layers, StashChanges;
        "Git: Apply a stash", Upload, ApplyStash;
        "Git: Delete a stash", Trash, DeleteStash;
        "Git: Undo the last commit", Undo, UndoCommit;
        "Git: New pull request", GitPullRequest, NewPull;
        "New file next to this one", FilePlus, CreateFile;
        "New folder next to this file", FolderPlus, CreateFolder;
        "Rename this file", Pencil, RenameFile;
        "Duplicate this file", Copy, DuplicateFile;
        "Move this file to the trash", Trash, TrashFile;
        "Show this file in the file manager", FolderOpen, ShowInFolder;
        "Copy relative path of this file", Copy, CopyRelativePath;
        "Terminal: Open in the folder of this file", Terminal, OpenTerminalHere;
        "Agent: New chat", MessageSquarePlus, NewChat;
        "Agent: Switch chat", MessageSquare, SwitchChat;
        "Agent: Reply to a message", Reply, ReplyToMessage;
        "Agent: Ask in a side chat", MessageSquarePlus, AskAside;
        "Agent: Close the side chat", Close, CloseAside;
        "Agent: Look at a subagent", Bot, WatchChild;
        "Agent: Go back to a message", History, GoBackInChat;
        "Agent: Continue from a message in another chat", GitBranch, BranchChat;
        "Agent: Undo going back", RotateCcw, UndoGoingBack;
        "Agent: Attach files", Paperclip, AttachFiles;
        "Agent: Stop", Stop, StopAgent;
        "API: New request", Send, NewRequest;
        "Open the menu of what is selected", Ellipsis, OpenMenu;
        "Git: Compare file with HEAD", GitCompare, DiffWithHead;
        "Git: Next change", ArrowDown, editor::NextChange;
        "Git: Previous change", ArrowUp, editor::PreviousChange;
        "Git: Stage this change", Plus, editor::StageChange;
        "Git: Revert change", RotateCcw, editor::RevertChange;
        "Git: Next conflict", ArrowDown, conflicts::NextConflict;
        "Git: Previous conflict", ArrowUp, conflicts::PreviousConflict;
        "Git: Keep the current lines of the conflict", Check, conflicts::KeepCurrent;
        "Git: Keep the incoming lines of the conflict", Check, conflicts::KeepIncoming;
        "Git: Keep both sides of the conflict", Check, conflicts::KeepBoth;
        "Git: Toggle inline blame", User, ToggleBlame;
        "API client", Send, ShowApi;
        "Terminal: Toggle", Terminal, ToggleTerminal;
        "Terminal: New", Plus, NewTerminal;
        "Terminal: Split right", Columns2, SplitRight;
        "Terminal: Split down", PanelBottom, SplitDown;
        "Git: Compare with a branch", GitCompare, ShowCompare;
        "Git: Pull requests", GitPullRequest, ShowPulls;
        "Tickets: GitHub Issues, Jira and Trello", Ticket, ShowTickets;
        "Tickets: New", Plus, CreateTicket;
        "Docker: Show containers", Layers, ShowDocker;
        "Toolbox", Wrench, OpenToolbox;
        "Git: When did it break?", History, OpenHunt;
        "Git: Film of this file", History, OpenFilm;
        "Work summary: daily, weekly or your own", Calendar, OpenReport;
        "Themes: Browse, create and import", Palette, OpenThemes;
        "File icons: Browse, import and change", Palette, OpenIcons;
        "Agent catalog: Install more agents", Bot, OpenAgents;
        "Language servers: Install more", Zap, OpenStore;
        "Toggle minimap", PanelRight, ToggleMinimap;
        "Git: Remotes, author and configuration", GitBranch, OpenGitSettings;
        "Find every TODO and FIXME", List, FindTodos;
        "Switch between form or list and text", FileText, ToggleView;
        "Show problems", AlertCircle, ShowProblems;
        "Next problem", AlertCircle, editor::NextProblem;
        "Install language server for this file", Download, InstallServer;
        "Restart language servers", Refresh, RestartServers;
        "Stop language servers", Stop, StopServers;
        "Format document", Wand, editor::Format;
        "Format selection", Wand, editor::FormatSelection;
        "Format with…", Wand, editor::FormatWith;
        "Change file language", Code, SelectLanguage;
        "Change theme", Palette, SelectTheme;
        "Theme for this project", Palette, SelectProjectTheme;
        "Import from VS Code, Zed or JetBrains", Download, ImportSettings;
        "Keyboard shortcuts", Keyboard, OpenKeymap;
        "Welcome tour", Sparkles, StartTour;
        "Go back", ArrowLeft, GoBack;
        "Go forward", ArrowRight, GoForward;
        "Save without formatting", Save, SaveWithoutFormatting;
        "New window", ExternalLink, NewWindow;
        "Toggle full screen", Maximize, ToggleFullScreen;
        "Copy path of this file", Copy, CopyPath;
        "Suggest code here with AI", Sparkles, editor::SuggestCode;
        "GitHub Copilot: account and usage", Copilot, ShowCopilot;
        "Expand selection", Maximize2, editor::ExpandSelection;
        "Shrink selection", Minimize2, editor::ShrinkSelection;
        "Join lines", CornerDownLeft, editor::JoinLines;
        "Transform to upper case", Type, editor::UpperCase;
        "Transform to lower case", Type, editor::LowerCase;
        "Go to implementation", ArrowUpRight, editor::GoToImplementation;
        "Go to type definition", ArrowUpRight, editor::GoToTypeDefinition;
        "Settings", Settings, OpenSettings;
        "Check for updates", Download, CheckForUpdates;
        "Trust this project", Shield, TrustProject;
        "Update EditAR and restart", Download, InstallUpdate;
        "About EditAR", Info, OpenAbout;
        "Open settings.json", Braces, OpenSettingsFile;
        "Zoom in", Plus, ZoomIn;
        "Zoom out", Minus, ZoomOut;
        "Reset zoom", Restore, ZoomReset;
        "Toggle frame meter", Gauge, ToggleFrameMeter;
        "Quit", Power, Quit;
    ]
}

macro_rules! handle {
    ($root:expr, $cx:expr, $($action:ident => |$this:ident, $window:ident, $inner:ident| $body:expr),* $(,)?) => {
        $root$(.on_action($cx.listener(|$this, _: &$action, $window, $inner| { let _ = &$window; $body; })))*
    };
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        settings::enter(self.root.as_deref(), cx);
        ui::apply_ui_scale(window, cx);
        self.sync_agent(cx);
        if settings::flag("frame_meter", cx) {
            self.frames.push_back(Instant::now());
            if self.frames.len() > 144 {
                self.frames.pop_front();
            }
            window.request_animation_frame();
        } else {
            self.frames.clear();
        }
        let glass = cx.theme().glass.is_some();
        if self.glass != Some(glass) {
            window.set_background_appearance(if glass {
                gpui::WindowBackgroundAppearance::Transparent
            } else {
                gpui::WindowBackgroundAppearance::Opaque
            });
            #[cfg(target_os = "macos")]
            window.on_next_frame(move |_, _| crate::os::blur(glass));
            self.glass = Some(glass);
        }
        let colors = cx.theme().colors;
        if let Some(tour) = &self.tour {
            let shell = div()
                .relative()
                .size_full()
                .font_ui(cx)
                .bg(colors.background)
                .text_color(colors.text)
                .child(tour.clone())
                .children(self.render_toasts(cx))
                .children(ui::overlay_layer(window, cx));
            return window_frame(shell, window);
        }
        let calm = self.calm.is_some();
        let zoomed = self.right && self.talker().read(cx).zoomed;
        let cached = || StyleRefinement::default().size_full();
        let left =
            self.left.then(|| {
                let view: gpui::AnyView = match self.panel {
                    Panel::Explorer => self.explorer.clone().into(),
                    Panel::Search => self.search.clone().into(),
                    Panel::Git => self.git_panel.clone().into(),
                    Panel::Api => self.api_panel.clone().into(),
                    Panel::Compare => self.compare.clone().into(),
                    Panel::Pulls => self.pulls.clone().into(),
                    Panel::Tickets => self.tickets.clone().into(),
                    Panel::Docker => self.docker.clone().into(),
                };
                let choice = self.render_folder_choice(cx);
                let repos = self.render_repo_choice(cx);
                let list = self.render_repo_list(cx);
                v_flex()
                    .flex_none()
                    .w(self.left_width)
                    .h_full()
                    .overflow_hidden()
                    .bg(colors.surface)
                    .children(choice)
                    .children(repos)
                    .child(
                        div().flex_1().min_h_0().w_full().child(
                            list.unwrap_or_else(|| view.cached(cached()).into_any_element()),
                        ),
                    )
            });
        let right = self.right.then(|| {
            let view = gpui::AnyView::from(self.talker()).cached(cached());
            v_flex()
                .map(|this| {
                    if zoomed {
                        this.flex_1().min_w_0()
                    } else {
                        this.flex_none().w(self.right_width)
                    }
                })
                .h_full()
                .overflow_hidden()
                .bg(colors.surface)
                .children(self.render_crew(cx))
                .child(div().flex_1().min_h_0().w_full().child(view))
        });
        let body = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_start()
            .on_drag_move(cx.listener(Self::resize))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    settings::release(cx);
                    for (key, width) in [
                        ("sidebar_width", this.left_width),
                        ("agent_width", this.right_width),
                    ] {
                        let width = f32::from(width).round();
                        if settings::get(key, cx).as_f64() != Some(width as f64) {
                            settings::set(key, json!(width), cx);
                        }
                    }
                }),
            );
        let mut near: Vec<AnyElement> = Vec::new();
        let mut far: Vec<AnyElement> = Vec::new();
        let sidebar = if settings::text("sidebar_side", cx) == "Right" {
            &mut far
        } else {
            &mut near
        };
        if !calm && settings::flag("activity_bar", cx) {
            sidebar.push(self.render_activity_bar(cx));
        }
        if let Some(left) = left {
            sidebar.push(left.into_any_element());
            sidebar.push(
                ResizeHandle::vertical(LEFT)
                    .on_reset(|_, cx| {
                        settings::set("sidebar_width", settings::default("sidebar_width"), cx)
                    })
                    .into_any_element(),
            );
        }
        let agent = if settings::text("agent_side", cx) == "Right" {
            &mut far
        } else {
            &mut near
        };
        if let Some(right) = right {
            agent.push(right.into_any_element());
            if !zoomed {
                agent.push(
                    ResizeHandle::vertical(RIGHT)
                        .on_reset(|_, cx| {
                            settings::set("agent_width", settings::default("agent_width"), cx)
                        })
                        .into_any_element(),
                );
            }
        }
        far.reverse();
        let body = body
            .children(near)
            .when(!zoomed, |this| this.child(self.render_middle(cx)))
            .children(far);
        let modal = self.modal.as_ref().map(|modal| {
            let at = modal.view.read(cx).at;
            let view = div().occlude().child(modal.view.clone());
            div()
                .id("modal-layer")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .pt(relative(0.08))
                .when(at.is_none(), |this| this.bg(colors.overlay))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.dismiss(window, cx)),
                )
                .child(match at {
                    Some(at) => gpui::anchored()
                        .position(at)
                        .snap_to_window_with_margin(px(8.))
                        .child(view)
                        .into_any_element(),
                    None => view.into_any_element(),
                })
        });
        let root = div()
            .key_context(if self.debugger.read(cx).is_active() {
                "Workspace Debugging"
            } else {
                "Workspace"
            })
            .track_focus(&self.focus);
        let shell = handle!(root, cx,
            OpenFiles => |this, window, cx| this.open_files("", window, cx),
            FocusNext => |this, window, cx| if this.modal.is_none() { ui::move_focus(true, &this.focus, window, cx) },
            FocusPrevious => |this, window, cx| if this.modal.is_none() { ui::move_focus(false, &this.focus, window, cx) },
            OpenPalette => |this, window, cx| this.open_files(">", window, cx),
            GoToLine => |this, window, cx| this.open_files(":", window, cx),
            GoToSymbol => |this, window, cx| this.pick_symbol(window, cx),
            NextResult => |this, window, cx| this.step_result(true, window, cx),
            PreviousResult => |this, window, cx| this.step_result(false, window, cx),
            GoToProjectSymbol => |this, window, cx| this.pick_project_symbol(window, cx),
            OpenFolder => |this, window, cx| this.pick_paths(true, Self::enter, window, cx),
            AddFolder => |this, window, cx| this.pick_paths(true, Self::add_folder, window, cx),
            SwitchFolder => |this, window, cx| this.pick_folder(false, window, cx),
            CompareVersion => |this, window, cx| this.pick_version(false, window, cx),
            RestoreVersion => |this, window, cx| this.pick_version(true, window, cx),
            RestoreDeleted => |this, window, cx| this.pick_deleted(window, cx),
            OpenFile => |this, window, cx| this.pick_paths(false, |this, path, window, cx| this.open(path, None, window, cx), window, cx),
            CloseProject => |this, window, cx| if this.folders.len() > 1 { this.pick_folder(true, window, cx) } else if this.root.is_some() { this.switch(None, window, cx) } else { this.toast("No project is open", false, cx) },
            CloseOtherWindows => |this, window, cx| this.close_other_windows(window, cx),
            OpenRecentFile => |this, window, cx| this.pick_recent_file(window, cx),
            OpenRecent => |this, window, cx| this.pick_recent(window, cx),
            NewFile => |this, window, cx| this.new_file(window, cx),
            Save => |this, window, cx| if let Some(editor) = this.active_editor() { this.save(&editor, window, cx) },
            SaveAs => |this, window, cx| if let Some(editor) = this.active_editor() { this.save_as(editor, window, cx) },
            SaveAll => |this, window, cx| for editor in this.editors() {
                if editor.read(cx).buffer.is_dirty() { this.save(&editor, window, cx) }
            },
            CloseTab => |this, window, cx| if this.active < this.pinned { this.toast("This tab is pinned. Unpin it to close it", false, cx) } else { this.close(this.active, window, cx) },
            PinTab => |this, _window, cx| this.pin_tab(this.active, cx),
            MoveTabLeft => |this, _window, cx| this.shift_tab(-1, cx),
            MoveTabRight => |this, _window, cx| this.shift_tab(1, cx),
            MoveTabToStart => |this, _window, cx| this.shift_tab(isize::MIN, cx),
            MoveTabToEnd => |this, _window, cx| this.shift_tab(isize::MAX, cx),
            SplitEditorRight => |this, window, cx| this.split(false, window, cx),
            SplitEditorDown => |this, window, cx| this.split(true, window, cx),
            NextGroup => |this, window, cx| this.step_pane(1, window, cx),
            PreviousGroup => |this, window, cx| this.step_pane(this.panes.others.len(), window, cx),
            MoveToNextGroup => |this, window, cx| this.send_to_pane(false, None, window, cx),
            JoinGroups => |this, window, cx| this.join_panes(window, cx),
            CloseOthers => |this, window, cx| this.close_many(Some(this.active), window, cx),
            CloseAll => |this, window, cx| this.close_many(None, window, cx),
            ReopenTab => |this, window, cx| if let Some(path) = this.closed.pop() { this.open(path, None, window, cx) },
            NextTab => |this, window, cx| this.activate((this.active + 1) % this.items.len().max(1), window, cx),
            PreviousTab => |this, window, cx| {
                let count = this.items.len().max(1);
                this.activate((this.active + count - 1) % count, window, cx)
            },
            ToggleSidebar => |this, window, cx| if this.left { this.hide_panel(window, cx) } else { this.reveal_panel(this.panel, window, cx) },
            ZoomAgent => |this, window, cx| {
                if !this.right { this.toggle_agent(window, cx) }
                this.talker().update(cx, |agent, cx| { agent.zoomed = !agent.zoomed; agent.look_around(cx); cx.notify() });
                window.focus(&this.talker().focus_handle(cx));
                cx.notify()
            },
            ToggleAgent => |this, window, cx| this.toggle_agent(window, cx),
            StartParallel => |this, window, cx| this.start_parallel(window, cx),
            NextTask => |this, window, cx| this.next_mate(window, cx),
            AskAgent => |this, window, cx| {
                if !this.right { this.toggle_agent(window, cx) }
                window.focus(&this.talker().focus_handle(cx))
            },
            ShowExplorer => |this, window, cx| this.show_panel(Panel::Explorer, window, cx),
            ShowGit => |this, window, cx| this.show_panel(Panel::Git, window, cx),
            ShowApi => |this, window, cx| if settings::flag("api_client", cx) { this.show_panel(Panel::Api, window, cx) },
            ToggleView => |this, window, cx| this.toggle_view(window, cx),
            ToggleTerminal => |this, window, cx| this.toggle_terminal(window, cx),
            NewTerminal => |this, window, cx| {
                this.bottom = true;
                this.dock = Dock::Terminal;
                this.terminals.update(cx, |terminals, cx| terminals.open(None, None, None, None, window, cx));
                cx.notify()
            },
            SplitRight => |this, window, cx| { this.show_terminal(window, cx); this.terminals.update(cx, |terminals, cx| terminals.split(false, window, cx)) },
            SplitDown => |this, window, cx| { this.show_terminal(window, cx); this.terminals.update(cx, |terminals, cx| terminals.split(true, window, cx)) },
            ShowCompare => |this, window, cx| this.show_panel(Panel::Compare, window, cx),
            ShowPulls => |this, window, cx| this.show_panel(Panel::Pulls, window, cx),
            CreateTicket => |this, window, cx| this.new_ticket(window, cx),
            ShowTickets => |this, window, cx| this.show_panel(Panel::Tickets, window, cx),
            ShowDocker => |this, window, cx| if docker::enabled(cx) { this.show_panel(Panel::Docker, window, cx) } else { this.toast("Docker was not found. You can turn this on in Settings › Terminal and Docker.", false, cx) },
            OpenFilm => |this, window, cx| this.open_film(window, cx),
            OpenHunt => |this, window, cx| if let Some(root) = this.near_root() {
                this.open_hunt(root.to_path_buf(), window, cx);
            },
            OpenReport => |this, window, cx| this.open_report(false, window, cx),
            OpenToolbox => |this, window, cx| this.open_toolbox(None, window, cx),
            OpenThemes => |this, window, cx| this.open_themes(false, window, cx),
            OpenIcons => |this, window, cx| this.open_icons(false, window, cx),
            OpenAgents => |this, window, cx| this.open_agents(window, cx),
            OpenStore => |this, window, cx| this.open_store(window, cx),
            ToggleMinimap => |_this, _w, cx| settings::toggle("minimap", cx),
            FindTodos => |this, window, cx| this.search_for(r"\b(TODO|FIXME|BUG|HACK|XXX)\b", "", true, window, cx),
            EditResults => |this, window, cx| this.edit_results(window, cx),
            SearchShape => |this, window, cx| {
                this.search.update(cx, |search, cx| search.by_shape(cx));
                this.reveal_panel(Panel::Search, window, cx)
            },
            ShowSearch => |this, window, cx| {
                let text = this.active_editor().and_then(|editor| editor.read(cx).selected_text()).filter(|text| !text.contains('\n'));
                match text {
                    Some(text) => {
                        this.search.update(cx, |search, cx| search.seed(text, cx));
                        this.reveal_panel(Panel::Search, window, cx)
                    }
                    None => this.show_panel(Panel::Search, window, cx),
                }
            },
            InstallUpdate => |this, window, cx| this.start_update(window, cx),
            OpenAbout => |this, window, cx| this.show_settings(Section::About, window, cx),
            CheckForUpdates => |this, window, cx| {
                this.show_settings(Section::About, window, cx);
                updates::check(true, cx);
            },
            RevealActive => |this, window, cx| {
                this.reveal_panel(Panel::Explorer, window, cx);
                this.explorer.update(cx, |explorer, cx| explorer.show_open(cx))
            },
            OpenGraph => |this, window, cx| this.open_graph(None, window, cx),
            OpenGitSettings => |this, window, cx| {
                this.open_graph(None, window, cx);
                if let Some(Item::Graph(graph)) = this.items.get(this.active) {
                    graph.clone().update(cx, |graph, cx| graph.show_settings(true, cx));
                }
            },
            FileHistory => |this, window, cx| if let Some(path) = this.items.get(this.active).and_then(|item| item.path(cx)) {
                this.open_graph(Some(path), window, cx)
            },
            SwitchBranch => |this, window, cx| this.pick_branch(window, cx),
            SwitchRepository => |this, window, cx| this.pick_repo(None, window, cx),
            NextRepository => |this, window, cx| this.next_repo(window, cx),
            Commit => |this, window, cx| this.git_job(Job::Commit, window, cx),
            CommitAndPush => |this, window, cx| this.git_job(Job::CommitAndPush, window, cx),
            AmendCommit => |this, window, cx| this.git_job(Job::Amend, window, cx),
            WriteCommit => |this, window, cx| this.git_job(Job::Write, window, cx),
            SplitCommits => |this, window, cx| this.git_job(Job::Split, window, cx),
            Push => |this, window, cx| this.git_job(Job::Push, window, cx),
            Pull => |this, window, cx| this.git_job(Job::Pull, window, cx),
            Fetch => |this, window, cx| this.git_job(Job::Fetch, window, cx),
            StageAll => |this, window, cx| this.git_job(Job::StageAll, window, cx),
            UnstageAll => |this, window, cx| this.git_job(Job::UnstageAll, window, cx),
            StageFile => |this, window, cx| this.git_job(Job::StageFile, window, cx),
            UnstageFile => |this, window, cx| this.git_job(Job::UnstageFile, window, cx),
            DiscardFile => |this, window, cx| this.git_job(Job::DiscardFile, window, cx),
            StashChanges => |this, window, cx| this.git_job(Job::Stash, window, cx),
            ApplyStash => |this, window, cx| this.pick_stash(false, window, cx),
            DeleteStash => |this, window, cx| this.pick_stash(true, window, cx),
            UndoCommit => |this, window, cx| this.git_job(Job::UndoCommit, window, cx),
            NewPull => |this, window, cx| this.new_pull(window, cx),
            CreateFile => |this, window, cx| this.near_file(|path, window, cx| crate::explorer::create(crate::explorer::home(&path), false, window, cx), window, cx),
            CreateFolder => |this, window, cx| this.near_file(|path, window, cx| crate::explorer::create(crate::explorer::home(&path), true, window, cx), window, cx),
            RenameFile => |this, window, cx| this.near_file(crate::explorer::rename, window, cx),
            DuplicateFile => |this, window, cx| this.near_file(|path, window, cx| crate::explorer::duplicate(&path, window, cx), window, cx),
            TrashFile => |this, window, cx| this.near_file(crate::explorer::trash, window, cx),
            ShowInFolder => |this, window, cx| this.near_file(|path, _, _| crate::os::reveal(&path), window, cx),
            CopyRelativePath => |this, window, cx| this.near_file(|path, window, cx| act(window, cx, move |this, _, cx| { let short = this.shown(&path); actions::copy(short, cx) }), window, cx),
            OpenTerminalHere => |this, window, cx| this.near_file(|path, window, cx| act(window, cx, move |this, window, cx| this.open_terminal_at(crate::explorer::home(&path), window, cx)), window, cx),
            NewChat => |this, window, cx| this.show_agent(|agent, _, cx| agent.new_chat(cx), window, cx),
            SwitchChat => |this, window, cx| this.pick_chat(window, cx),
            ReplyToMessage => |this, window, cx| this.pick_reply(window, cx),
            AskAside => |this, window, cx| this.show_agent(|agent, window, cx| agent.ask_aside(None, window, cx), window, cx),
            CloseAside => |this, window, cx| this.close_side(window, cx),
            WatchChild => |this, window, cx| this.pick_child(window, cx),
            GoBackInChat => |this, window, cx| this.pick_point(true, window, cx),
            BranchChat => |this, window, cx| this.pick_point(false, window, cx),
            UndoGoingBack => |this, window, cx| this.show_agent(|agent, _, cx| agent.undo_going_back(cx), window, cx),
            AttachFiles => |this, window, cx| this.show_agent(|agent, window, cx| agent.attach(window, cx), window, cx),
            StopAgent => |this, window, cx| this.talker().update(cx, |agent, cx| agent.stop(cx)),
            NewRequest => |this, window, cx| this.new_request(api::ApiStore::blank(), window, cx),
            OpenMenu => |this, window, cx| this.open_menu(window, cx),
            DiffWithHead => |this, window, cx| if let Some(path) = this.active_editor().and_then(|editor| editor.read(cx).path.clone()) {
                this.diff_with_head(path, window, cx)
            },
            OpenSettings => |this, window, cx| this.open_settings(window, cx),
            OpenSettingsFile => |this, window, cx| this.open_settings_file(window, cx),
            SelectTheme => |this, window, cx| this.pick_theme(window, cx),
            SelectProjectTheme => |this, window, cx| this.pick_project_theme(window, cx),
            ImportSettings => |this, window, cx| this.open_import(None, window, cx),
            SelectLanguage => |this, window, cx| this.pick_language(window, cx),
            ShowProblems => |this, window, cx| this.show_problems(window, cx),
            GoBack => |this, window, cx| this.walk(false, window, cx),
            GoForward => |this, window, cx| this.walk(true, window, cx),
            SaveWithoutFormatting => |this, window, cx| if let Some(editor) = this.active_editor() {
                if editor.read(cx).path.is_some() && !editor.read(cx).changed_on_disk() { editor.update(cx, |editor, cx| editor.write(cx)) } else { this.save(&editor, window, cx) }
            },
            NewWindow => |_this, _w, cx| cx.defer(|cx| crate::open_window(None, cx)),
            ToggleFullScreen => |_this, window, _cx| window.toggle_fullscreen(),
            CopyPath => |this, _w, cx| if let Some(path) = this.active_path(cx) {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.to_string_lossy().into_owned()));
                this.toast("Path copied", false, cx)
            },
            OpenKeymap => |this, window, cx| this.show_settings(Section::Keyboard, window, cx),
            StopServers => |this, _w, cx| if this.root.is_some() {
                this.servers().iter().for_each(|lsp| lsp.update(cx, |lsp, cx| lsp.pause(cx)));
                this.toast("Language servers stopped. “Restart all” brings them back.", false, cx)
            },
            RunProject => |this, w, cx| { this.start(Wanted::Run, w, cx) },
            BuildProject => |this, w, cx| { this.start(Wanted::Build, w, cx) },
            DebugProject => |this, w, cx| { this.debug_or_go_on(w, cx) },
            StopDebugger => |this, _w, cx| this.debugger.update(cx, |debugger, cx| debugger.close(cx)),
            RestartDebugger => |this, _w, cx| this.debugger.update(cx, |debugger, cx| debugger.restart(cx)),
            StepOver => |this, _w, cx| this.debugger.update(cx, |debugger, cx| debugger.go("next", cx)),
            StepInto => |this, _w, cx| this.debugger.update(cx, |debugger, cx| debugger.go("stepIn", cx)),
            StepOut => |this, _w, cx| this.debugger.update(cx, |debugger, cx| debugger.go("stepOut", cx)),
            RunToCursor => |this, _w, cx| if let Some((path, line, _)) = this.spot(cx) {
                this.debugger.update(cx, |debugger, cx| debugger.run_to(&path, line - 1, cx))
            },
            ToggleBreakpoint => |this, _w, cx| if let Some((path, line, _)) = this.spot(cx) {
                if debug::can_break(&path) {
                    this.debugger.update(cx, |debugger, cx| debugger.toggle_break(&path, line - 1, cx))
                } else {
                    this.toast("Programs cannot stop in this kind of file", false, cx)
                }
            },
            EditBreakpoint => |this, window, cx| this.edit_breakpoint(window, cx),
            ShowDebugger => |this, window, cx| this.show_debugger(window, cx),
            ShowTests => |this, window, cx| this.show_tests(window, cx),
            RunAllTests => |this, _w, cx| this.run_tests(|_, _| Some(Scope::All), false, cx),
            CoverTests => |this, _w, cx| this.run_tests(|_, _| Some(Scope::All), true, cx),
            RunFailedTests => |this, _w, cx| this.run_tests(|_, _| Some(Scope::Failed), false, cx),
            RunFileTests => |this, _w, cx| this.run_tests(|this, cx| this.active_path(cx).filter(|path| tests::find::may_hold_tests(path)).map(Scope::File), false, cx),
            RunNearestTest => |this, _w, cx| this.run_tests(Self::nearest_test, false, cx),
            RepeatTests => |this, _w, cx| this.tests.update(cx, |tests, cx| tests.repeat(cx)),
            StopTests => |this, _w, cx| this.tests.update(cx, |tests, cx| tests.stop(cx)),
            DebugNearestTest => |this, _w, cx| match this.nearest_test(cx) {
                Some(Scope::Test(path, group, name)) => this.tests.update(cx, |tests, cx| tests.launch(&path, &group, &name, cx)),
                _ => this.toast("There is no test here", false, cx),
            },
            ToggleVim => |this, _w, cx| {
                let on = !settings::flag("vim", cx);
                settings::set("vim", json!(on), cx);
                this.toast(if on { "Vim mode on. Press i to type and Esc to go back. Space opens a menu" } else { "Vim mode off" }, false, cx)
            },
            VimHelp => |this, window, cx| this.vim_help(window, cx),
            Alternate => |this, window, cx| {
                let now = this.active_path(cx);
                let last = this.recent.iter().find(|path| Some(*path) != now.as_ref()).cloned();
                if let Some(path) = last { this.open(path, None, window, cx) }
            },
            SaveAndClose => |this, window, cx| this.vim_leave(true, window, cx),
            CloseWithoutSaving => |this, window, cx| this.vim_leave(false, window, cx),
            Reload => |this, _w, cx| if let Some(editor) = this.active_editor() { editor.update(cx, |editor, cx| editor.reload(cx)) },
            PanelLeft => |this, window, cx| this.vim_panel(0, window, cx),
            PanelRight => |this, window, cx| this.vim_panel(2, window, cx),
            PanelUp => |this, window, cx| this.vim_panel(1, window, cx),
            PanelDown => |this, window, cx| this.vim_panel(3, window, cx),
            PanelNext => |this, window, cx| this.vim_panel(4, window, cx),
            ToggleFocusMode => |this, window, cx| this.toggle_focus_mode(window, cx),
            OpenCommands => |this, window, cx| this.show_settings(Section::Commands, window, cx),
            ChangeRun => |this, window, cx| this.assign("run", window, cx),
            ChangeBuild => |this, window, cx| this.assign("build", window, cx),
            StartTour => |this, window, cx| this.start_tour(window, cx),
            InstallServer => |this, _w, cx| this.install_server(cx),
            TrustProject => |this, window, cx| this.ask_trust(window, cx),
            ShowCopilot => |_this, window, cx| {
                let size = window.viewport_size();
                chrome::copilot_menu(gpui::point(size.width, size.height), window, cx)
            },
            RestartServers => |this, _w, cx| this.servers().iter().for_each(|lsp| lsp.update(cx, |lsp, cx| lsp.restart(cx))),
            ToggleBlame => |_this, _w, cx| settings::toggle("inline_blame", cx),
            ToggleInlayHints => |this, _w, cx| {
                settings::toggle("inlay_hints", cx);
                for editor in this.editors() {
                    editor.update(cx, |editor, cx| editor.refresh_extras(cx));
                }
            },
            ToggleLenses => |this, _w, cx| {
                settings::toggle("code_lens", cx);
                for editor in this.editors() {
                    editor.update(cx, |editor, cx| editor.refresh_extras(cx));
                }
            },
            ToggleFrameMeter => |_this, _w, cx| settings::toggle("frame_meter", cx),
            MoveSidebar => |_this, _w, cx| swap_side("sidebar_side", cx),
            MoveAgent => |_this, _w, cx| swap_side("agent_side", cx),
            ToggleActivityBar => |_this, _w, cx| settings::toggle("activity_bar", cx),
            LayoutSettings => |this, window, cx| this.show_settings(Section::Layout, window, cx),
            ResetLayout => |this, window, cx| this.reset_layout(window, cx),
            ZoomIn => |this, _w, cx| this.zoom(1, cx),
            ZoomOut => |this, _w, cx| this.zoom(-1, cx),
            ZoomReset => |this, _w, cx| this.zoom(0, cx),
            Cancel => |this, window, cx| if this.modal.is_none() && this.calm.is_some() { this.toggle_focus_mode(window, cx) } else { this.dismiss(window, cx) },
            Quit => |this, window, cx| if this.may_close(window, cx) { window.remove_window() },
        )
        .on_action(cx.listener(|this, action: &RunCustom, window, cx| {
            match commands::all(this.root.as_deref(), cx).into_iter().find(|(one, _)| one.name == action.name) {
                Some((custom, _)) => this.run_custom(custom, window, cx),
                None => cx.propagate(),
            }
        }))
        .on_action(cx.listener(|this, _: &editor::Escape, window, cx| if this.calm.is_some() { this.toggle_focus_mode(window, cx) }))
        .capture_key_up(cx.listener(|this, _, _, _| this.pressed = None))
        .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
            this.pressed = None;
            settings::enter(this.root.as_deref(), cx)
        }))
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .font_ui(cx)
        .bg(colors.background)
        .text_color(colors.text)
        .when(!calm, |this| this.child(self.render_title_bar(window, cx)))
        .child(body)
        .when(!calm && settings::flag("status_bar", cx), |this| this.child(self.render_status_bar(cx)))
        .when(calm, |this| {
            this.child(
                div().id("calm-exit").group("calm-exit").absolute().top_0().right_0().p_3().w(rems_from_px(190.)).flex().justify_end().child(
                    div().invisible().group_hover("calm-exit", |style| style.visible()).child(
                        Button::new("leave-focus", "Leave focus mode").size(ButtonSize::Compact).key_hint("Esc").on_click(cx.listener(|this, _, window, cx| this.toggle_focus_mode(window, cx))),
                    ),
                ),
            )
        })
        .children(self.render_pilot_card(cx).filter(|_| !calm && !self.update_open))
        .children(self.render_update_card(cx).filter(|_| !calm))
        .children(vim::view::floating(cx).filter(|_| self.active_editor().is_none_or(|editor| !editor.read(cx).focus.is_focused(window))).map(|panel| panel.absolute().bottom(rems_from_px(40.)).left(rems_from_px(60.))))
        .children(self.render_toasts(cx))
        .children(modal)
        .children(ui::overlay_layer(window, cx));
        window_frame(shell, window)
    }
}
