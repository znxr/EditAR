use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, LazyLock, Mutex, RwLock},
};

use gpui::{App, IntoElement, ParentElement, Rems, RenderOnce, Styled, Window, div, img, svg};

use crate::{Color, rems_from_px};

static OWN: RwLock<Vec<Arc<Path>>> = RwLock::new(Vec::new());
static KNOWN: LazyLock<Mutex<HashMap<Arc<Path>, u16>>> = LazyLock::new(Mutex::default);

pub fn own_icon(path: impl AsRef<Path>) -> Option<IconName> {
    let mut known = KNOWN.lock().ok()?;
    if let Some(ix) = known.get(path.as_ref()) {
        return Some(IconName::Own(*ix));
    }
    let mut own = OWN.write().ok()?;
    let ix = u16::try_from(own.len()).ok()?;
    let path: Arc<Path> = path.as_ref().into();
    own.push(path.clone());
    known.insert(path, ix);
    Some(IconName::Own(ix))
}

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum IconName {
            $($variant),*,
            Own(u16),
        }

        impl IconName {
            pub const fn path(self) -> &'static str {
                match self {
                    $(Self::$variant => concat!("icons/", $file, ".svg"),)*
                    Self::Own(_) => "icons/file_code.svg",
                }
            }
        }
    };
}

icons! {
    Activity => "activity",
    AlertCircle => "alert_circle",
    AlertTriangle => "alert_triangle",
    ArrowDown => "arrow_down",
    ArrowLeft => "arrow_left",
    ArrowLeftRight => "arrow_left_right",
    ArrowRight => "arrow_right",
    ArrowUpDown => "arrow_up_down",
    ArrowUp => "arrow_up",
    ArrowUpRight => "arrow_up_right",
    AtSign => "at_sign",
    BarChart => "bar_chart",
    Bookmark => "bookmark",
    Bot => "bot",
    AgentClaude => "agent_claude",
    AgentCodex => "agent_codex",
    Braces => "braces",
    Brain => "brain",
    Bug => "bug",
    Calendar => "calendar",
    CheckCircle => "check_circle",
    Check => "check",
    ChevronDown => "chevron_down",
    ChevronLeft => "chevron_left",
    ChevronRight => "chevron_right",
    ChevronUp => "chevron_up",
    Clock => "clock",
    Close => "close",
    Code => "code",
    Columns2 => "columns_2",
    Columns => "columns",
    Command => "command",
    Copy => "copy",
    CornerDownLeft => "corner_down_left",
    Cpu => "cpu",
    Database => "database",
    Download => "download",
    Ellipsis => "ellipsis",
    ExternalLink => "external_link",
    EyeOff => "eye_off",
    Eye => "eye",
    FileCode => "file_code",
    FilePlus => "file_plus",
    FileText => "file_text",
    Filter => "filter",
    FilterX => "filter_x",
    FolderOpen => "folder_open",
    FolderPlus => "folder_plus",
    Folder => "folder",
    Function => "function",
    GitCompare => "git_compare",
    GitPullRequest => "git_pull_request",
    Flask => "flask",
    Gauge => "gauge",
    GitBranch => "git_branch",
    Globe => "globe",
    HardDrive => "hard_drive",
    Hash => "hash",
    HelpCircle => "help_circle",
    History => "history",
    Info => "info",
    Github => "github",
    Copilot => "copilot",
    Jira => "jira",
    Trello => "trello",
    Keyboard => "keyboard",
    Key => "key",
    Layers => "layers",
    Lightbulb => "lightbulb",
    Link => "link",
    ListFilter => "list_filter",
    List => "list",
    ListTree => "list_tree",
    Loader => "loader",
    Lock => "lock",
    Logout => "logout",
    Maximize2 => "maximize_2",
    Maximize => "maximize",
    MessageSquarePlus => "message_square_plus",
    MessageSquare => "message_square",
    Minimize2 => "minimize_2",
    Minimize => "minimize",
    Minus => "minus",
    Moon => "moon",
    Palette => "palette",
    PanelBottom => "panel_bottom",
    PanelLeft => "panel_left",
    PanelRight => "panel_right",
    Paperclip => "paperclip",
    Pause => "pause",
    Pencil => "pencil",
    Pin => "pin",
    PlayCircle => "play_circle",
    Play => "play",
    Quote => "quote",
    Reply => "reply",
    Plug => "plug",
    Plus => "plus",
    Redo => "redo",
    Power => "power",
    RefreshCcw => "refresh_ccw",
    Refresh => "refresh",
    Restore => "restore",
    RotateCcw => "rotate_ccw",
    Save => "save",
    Search => "search",
    Send => "send",
    Server => "server",
    Settings => "settings",
    Share => "share",
    Shield => "shield",
    SortAsc => "sort_asc",
    SortDesc => "sort_desc",
    Sparkles => "sparkles",
    Star => "star",
    StepInto => "step_into",
    StepOut => "step_out",
    StepOver => "step_over",
    Stop => "stop",
    Sun => "sun",
    Table => "table",
    Tag => "tag",
    Terminal => "terminal",
    Ticket => "ticket",
    Trash => "trash",
    Undo => "undo",
    Type => "type",
    Unplug => "unplug",
    Upload => "upload",
    User => "user",
    Wand => "wand",
    Workflow => "workflow",
    Hammer => "hammer",
    Target => "target",
    Wrench => "wrench",
    XCircle => "x_circle",
    Zap => "zap",
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum IconSize {
    XSmall,
    #[default]
    Small,
    Medium,
    Large,
}

impl IconSize {
    pub fn px(self) -> Rems {
        rems_from_px(match self {
            Self::XSmall => 12.,
            Self::Small => 14.,
            Self::Medium => 16.,
            Self::Large => 20.,
        })
    }
}

#[derive(IntoElement)]
pub struct Icon {
    name: IconName,
    size: IconSize,
    color: Color,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: IconSize::default(),
            color: Color::IconMuted,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let IconName::Own(ix) = self.name {
            let path = OWN
                .read()
                .ok()
                .and_then(|own| own.get(ix as usize).cloned());
            let size = self.size.px();
            return div()
                .size(size)
                .flex_none()
                .children(path.map(|path| img(path).size(size)))
                .into_any_element();
        }
        svg()
            .path(self.name.path())
            .size(self.size.px())
            .flex_none()
            .text_color(self.color.hsla(cx))
            .into_any_element()
    }
}
