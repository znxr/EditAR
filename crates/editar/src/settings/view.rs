use std::{ops::Range, path::PathBuf};

use gpui::{
    EventEmitter, FocusHandle, Focusable, ScrollHandle, Subscription, point, transparent_black,
    uniform_list,
};
use serde_json::{Value, json};
use theme::{Accent, Appearance, ThemePreview};
use ui::{CountBadge, EmptyState, ListItem, Switch, WithBar, menu::Cancel, prelude::*};

use crate::{
    agent::AgentPanel,
    agent::{agents, catalog},
    commands::CommandsView,
    language::lsp::{Lsp, SERVERS, strings},
    language::options::{self, OptionsView},
    language::tools::{TOOLS, Tool, named},
    services::ServicesView,
    settings,
    settings::keymap,
    settings::keymaps,
    settings::languages::LanguagesView,
    workspace::{act, updates},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Appearance,
    Layout,
    Editor,
    Git,
    Terminal,
    Agent,
    Services,
    Servers,
    Commands,
    Keyboard,
    Vim,
    About,
}

impl Section {
    const ALL: [Self; 12] = [
        Self::Appearance,
        Self::Layout,
        Self::Editor,
        Self::Git,
        Self::Terminal,
        Self::Agent,
        Self::Services,
        Self::Servers,
        Self::Commands,
        Self::Keyboard,
        Self::Vim,
        Self::About,
    ];

    fn words(self) -> &'static str {
        match self {
            Self::Appearance => "appearance look theme color dark light mode",
            Self::Layout => "layout panels position window",
            Self::Editor => "editor code typing file",
            Self::Git => "git source control version commit",
            Self::Terminal => "terminal console shell docker containers",
            Self::Agent => "agent ai assistant chat claude codex gemini model",
            Self::Services => {
                "services mcp connect integrations sentry notion atlassian playwright keys"
            }
            Self::Servers => "language servers lsp formatters linters tools",
            Self::Commands => "custom commands palette shortcut",
            Self::Keyboard => "keyboard shortcuts keybindings keymap hotkeys",
            Self::Vim => "vim neovim modal keys leader ideavim",
            Self::About => "about version files update license",
        }
    }

    fn describe(self) -> (&'static str, IconName, &'static str) {
        match self {
            Self::Appearance => (
                "Appearance",
                IconName::Palette,
                "Theme, glass, accent, font sizes and density.",
            ),
            Self::Layout => (
                "Layout",
                IconName::Columns2,
                "Where each panel goes and how wide it is. Saved as you drag.",
            ),
            Self::Editor => (
                "Editor",
                IconName::Code,
                "Typing, formatting and what the code view shows.",
            ),
            Self::Git => (
                "Git",
                IconName::GitBranch,
                "Fetching, the graph, blame and author pictures.",
            ),
            Self::Terminal => (
                "Terminal and Docker",
                IconName::Terminal,
                "The shell, its text and the containers panel.",
            ),
            Self::Agent => (
                "Agent",
                IconName::Sparkles,
                "Which coding agent the side panel talks to, its model, reasoning and permissions.",
            ),
            Self::Services => (
                "Services",
                IconName::Plug,
                "Connect the agent to the tools you work with. Any service with MCP works.",
            ),
            Self::Servers => (
                "Language servers",
                IconName::Zap,
                "Completion, errors and navigation for each language, with its formatters and linters.",
            ),
            Self::Commands => (
                "Custom commands",
                IconName::Command,
                "Your own entries in the command palette, with a shortcut if you want one.",
            ),
            Self::Keyboard => (
                "Keyboard shortcuts",
                IconName::Keyboard,
                "Start from the editor you know, then click any keystroke to change it.",
            ),
            Self::Vim => (
                "Vim mode",
                IconName::Terminal,
                "Normal, insert and visual modes in the editor, and hjkl to move around the rest of EditAR.",
            ),
            Self::About => ("About", IconName::Info, "Version, updates and files."),
        }
    }
}

fn finds(text: &str, word: &str) -> bool {
    let root = word.trim_end_matches('s');
    text.contains(if root.len() > 2 { root } else { word })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Group {
    Installed,
    Suggested,
    Formatter,
    Linter,
}

struct Offer {
    group: Group,
    name: SharedString,
    detail: SharedString,
    failure: Option<SharedString>,
    state: (&'static str, Color),
    control: AnyElement,
}

impl Offer {
    fn row(self, keys: &'static [&'static str]) -> Row {
        Row {
            keys,
            label: self.name,
            detail: self.failure.unwrap_or(self.detail),
            control: h_flex()
                .gap_3()
                .child(
                    Label::new(self.state.0)
                        .size(LabelSize::Small)
                        .color(self.state.1),
                )
                .child(self.control)
                .into_any_element(),
            stacked: false,
        }
    }
}

struct Row {
    keys: &'static [&'static str],
    label: SharedString,
    detail: SharedString,
    control: AnyElement,
    stacked: bool,
}

struct Shortcut {
    title: String,
    name: &'static str,
    context: Option<String>,
    raw: String,
    keys: SharedString,
    custom: bool,
    clash: Option<String>,
}

pub struct SettingsView {
    lsp: Option<Entity<Lsp>>,
    agent: Entity<AgentPanel>,
    section: Section,
    search: Entity<TextInput>,
    font: Entity<TextInput>,
    family: String,
    pub commands: Entity<CommandsView>,
    services: Entity<ServicesView>,
    languages: Entity<LanguagesView>,
    options: Option<Entity<OptionsView>>,
    pub page: usize,
    shortcuts: Vec<Shortcut>,
    recording: Option<(usize, Subscription)>,
    strokes: Vec<String>,
    pause: Option<gpui::Task<()>>,
    adding: Option<&'static str>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<()> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn spaced(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn shortcuts(cx: &App) -> Vec<Shortcut> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let bindings: Vec<_> = keymap.bindings().collect();
    let mut out: Vec<_> = bindings
        .iter()
        .enumerate()
        .filter(|(ix, binding)| {
            let hidden = [
                "text_input::",
                "menu::",
                "context_menu::",
                "workspace::RunCustom",
            ];
            let name = binding.action().name();
            !gpui::is_no_action(binding.action())
                && !hidden.iter().any(|prefix| name.starts_with(prefix))
                && !ui::is_shadowed(&bindings, *ix)
        })
        .map(|(_, binding)| {
            let name = binding.action().name();
            let context = binding.predicate().map(|predicate| predicate.to_string());
            let raw = binding
                .keystrokes()
                .iter()
                .map(|key| key.inner().unparse())
                .collect::<Vec<_>>()
                .join(" ");
            Shortcut {
                title: spaced(name.rsplit("::").next().unwrap_or(name)),
                custom: keymap::is_custom(name, &context, &raw, cx),
                keys: ui::key_binding_text(binding),
                name,
                context,
                raw,
                clash: None,
            }
        })
        .collect();
    let free = cx.all_action_names().iter().copied().filter(|name| {
        *name != "workspace::RunCustom"
            && ["workspace::", "editor::", "terminal::", "explorer::"]
                .iter()
                .any(|place| name.starts_with(place))
    });
    let free: Vec<_> = free
        .filter(|name| !out.iter().any(|shortcut| shortcut.name == *name))
        .collect();
    out.extend(free.into_iter().map(|name| Shortcut {
        title: spaced(name.rsplit("::").next().unwrap_or(name)),
        name,
        context: Some(keymaps::context(name).into()),
        raw: String::new(),
        keys: "".into(),
        custom: false,
        clash: None,
    }));
    let clashes: Vec<_> = out
        .iter()
        .map(|one| {
            out.iter()
                .find(|other| {
                    !one.raw.is_empty()
                        && other.raw == one.raw
                        && other.context == one.context
                        && other.name != one.name
                })
                .map(|other| other.title.clone())
        })
        .collect();
    out.iter_mut()
        .zip(clashes)
        .for_each(|(one, clash)| one.clash = clash);
    out.sort_by_key(|shortcut| (!shortcut.name.starts_with("workspace"), shortcut.name));
    out
}

impl SettingsView {
    pub fn new(
        root: Option<PathBuf>,
        lsp: Option<Entity<Lsp>>,
        agent: Entity<AgentPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search settings")
                .icon(IconName::Search)
                .compact()
        });
        let family = settings::text("font_family", cx);
        let font = cx.new(|cx| TextInput::new(cx).with_text(family.clone()).compact());
        let copilot = crate::copilot::shared(cx);
        let mut subscriptions = vec![
            cx.observe(&agent, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, _, cx| {
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }),
            cx.subscribe(&font, |_, input, event, cx| {
                if *event == TextInputEvent::Submitted {
                    let family = input.read(cx).text().trim().to_string();
                    settings::set("font_family", json!(family), cx);
                }
            }),
            cx.observe_global::<settings::Settings>(|this, cx| {
                let family = settings::text("font_family", cx);
                if std::mem::replace(&mut this.family, family.clone()) != family {
                    this.font.update(cx, |font, cx| font.set_text(family, cx));
                }
                cx.notify()
            }),
            cx.observe_global::<agents::Installs>(|_, cx| cx.notify()),
            cx.observe(&copilot, |_, _, cx| cx.notify()),
        ];
        subscriptions.extend(
            lsp.as_ref()
                .map(|lsp| cx.observe(lsp, |_, _, cx| cx.notify())),
        );
        Self {
            lsp,
            agent,
            section: Section::Appearance,
            search,
            font,
            family,
            commands: cx.new(|cx| CommandsView::new(root, cx)),
            services: cx.new(ServicesView::new),
            languages: cx.new(LanguagesView::new),
            options: None,
            page: 0,
            shortcuts: shortcuts(cx),
            recording: None,
            strokes: Vec::new(),
            pause: None,
            adding: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.section, section) != section {
            self.page = 0;
        }
        self.options = None;
        self.recording = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.search.update(cx, |search, cx| search.clear(cx));
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text().trim().to_lowercase()
    }

    fn rows(&self, section: Section, cx: &mut Context<Self>) -> Vec<Row> {
        let toggle = |key: &'static [&'static str; 1],
                      label: &'static str,
                      detail: &'static str,
                      cx: &App| Row {
            keys: key,
            label: label.into(),
            detail: detail.into(),
            control: Switch::new(key[0], settings::flag(key[0], cx))
                .on_click(move |_, _, cx| settings::toggle(key[0], cx))
                .into_any_element(),
            stacked: false,
        };
        let row = |keys: &'static [&'static str],
                   label: &'static str,
                   detail: &'static str,
                   control: AnyElement| Row {
            keys,
            label: label.into(),
            detail: detail.into(),
            control,
            stacked: false,
        };
        match section {
            Section::Appearance => {
                let mut rows = vec![
                    Row {
                        stacked: true,
                        ..row(
                            &["theme"],
                            "Theme",
                            "Color scheme for every project, unless you choose one only for this project.",
                            theme_cards(self.lsp.as_ref().map(|lsp| lsp.read(cx).root.clone()), cx)
                                .into_any_element(),
                        )
                    },
                    Row {
                        stacked: true,
                        ..row(
                            &["accent"],
                            "Accent color",
                            "Focus rings, selections, primary buttons and the cursor.",
                            swatches(cx).into_any_element(),
                        )
                    },
                    toggle(
                        &["glass"],
                        "Glass",
                        "Let the blurred desktop show through the window. Text stays sharp.",
                        cx,
                    ),
                ];
                if cfg!(windows) {
                    rows.pop();
                } else if settings::flag("glass", cx) {
                    let levels = [
                        ("Subtle", json!(0.92)),
                        ("Balanced", json!(0.82)),
                        ("Strong", json!(0.7)),
                    ];
                    rows.push(row(
                        &["glass_opacity"],
                        "Glass strength",
                        "How much of the desktop shows through.",
                        segmented("glass_opacity", levels, cx),
                    ));
                }
                let density = [
                    ("Comfortable", json!("Comfortable")),
                    ("Compact", json!("Compact")),
                ];
                rows.extend([
                    row(
                        &["icon_pack", "file icons"],
                        "File icons",
                        "See and install packs from Open VSX and Zed, or use your own pictures.",
                        crate::settings::icons::picker(cx),
                    ),
                    row(
                        &["density"],
                        "Density",
                        "Size of rows, buttons, fields and margins.",
                        segmented("density", density, cx),
                    ),
                    row(
                        &["ui_font_size"],
                        "Interface font size",
                        "Text size for panels, menus and tabs.",
                        font_size("ui_font_size", cx),
                    ),
                    row(
                        &["font_size"],
                        "Editor font size",
                        "Text size for code, diffs and code blocks.",
                        font_size("font_size", cx),
                    ),
                    row(
                        &["font_family"],
                        "Editor font",
                        "Any installed monospace family. Press Enter to apply.",
                        div()
                            .w(rems_from_px(220.))
                            .child(self.font.clone())
                            .into_any_element(),
                    ),
                    row(
                        &["line_height"],
                        "Line spacing",
                        "Height of each line of code.",
                        segmented(
                            "line_height",
                            same(["Compact", "Comfortable", "Relaxed"]),
                            cx,
                        ),
                    ),
                    toggle(
                        &["high_contrast"],
                        "High contrast",
                        "Accessibility: clearer text, code and borders in any theme.",
                        cx,
                    ),
                    toggle(
                        &["reduce_motion"],
                        "Reduce motion",
                        "Accessibility: panels and scrolling move at once, without animation.",
                        cx,
                    ),
                    toggle(
                        &["smooth_scroll"],
                        "Smooth scrolling",
                        "Glides when you use a mouse wheel.",
                        cx,
                    ),
                    toggle(
                        &["frame_meter"],
                        "Frame meter",
                        "Draws continuously and shows frames per second in the status bar.",
                        cx,
                    ),
                ]);
                rows
            }
            Section::Layout => {
                let sides = || same(["Left", "Right"]);
                let widths = |key: &'static str, from: u64, cx: &App| {
                    number(
                        key,
                        (0..=10).map(|step| from + step * 40).collect(),
                        " px",
                        cx,
                    )
                };
                vec![
                    row(
                        &["sidebar_side"],
                        "Sidebar",
                        "Explorer, search, source control and API client.",
                        segmented("sidebar_side", sides(), cx),
                    ),
                    row(
                        &["agent_side"],
                        "Agent",
                        "Both panels can share a side.",
                        segmented("agent_side", sides(), cx),
                    ),
                    row(
                        &["sidebar_width"],
                        "Sidebar width",
                        "You can also drag its edge. Double click the edge to reset it.",
                        widths("sidebar_width", 200, cx),
                    ),
                    row(
                        &["agent_width"],
                        "Agent width",
                        "You can also drag its edge. Double click the edge to reset it.",
                        widths("agent_width", 320, cx),
                    ),
                    row(
                        &["git_details"],
                        "Commit details in the graph",
                        "Where a commit opens when you click it.",
                        segmented("git_details", same(["Below", "Right"]), cx),
                    ),
                    row(
                        &["graph_widths"],
                        "Graph columns and panels",
                        "Sizes you dragged in the Git graph.",
                        Label::new(if settings::is_default("graph_widths", cx) {
                            "Default"
                        } else {
                            "Custom"
                        })
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .into_any_element(),
                    ),
                    toggle(
                        &["activity_bar"],
                        "Activity bar",
                        "The column of icons. Without it, use the shortcuts or the command palette.",
                        cx,
                    ),
                    row(
                        &["terminal_side"],
                        "Terminal",
                        "Below the code or beside it.",
                        segmented("terminal_side", same(["Bottom", "Right"]), cx),
                    ),
                    row(
                        &["terminal_height"],
                        "Terminal height",
                        "When it is at the bottom. You can also drag its edge.",
                        number(
                            "terminal_height",
                            (0..=8).map(|step| 160 + step * 70).collect(),
                            " px",
                            cx,
                        ),
                    ),
                    toggle(
                        &["breadcrumbs"],
                        "Breadcrumbs",
                        "Folder, file, class and method above the code. Click one to move around.",
                        cx,
                    ),
                    toggle(
                        &["status_bar"],
                        "Status bar",
                        "Branch, problems, cursor and language at the bottom.",
                        cx,
                    ),
                    row(
                        &["open_project"],
                        "Open projects in",
                        "When you pick one from the title bar and another is already open.",
                        segmented("open_project", same(["This window", "New window"]), cx),
                    ),
                    toggle(
                        &["restore_tabs"],
                        "Restore tabs",
                        "Opens the files you had when you come back to a project.",
                        cx,
                    ),
                    toggle(
                        &["keep_unsaved"],
                        "Keep unsaved changes",
                        "Closes without asking. Your notes and unsaved changes are there when you come back.",
                        cx,
                    ),
                    toggle(
                        &["explorer_reveal"],
                        "Follow the open file",
                        "Moves the explorer to it when you change tabs. If off, the button above the files takes you there.",
                        cx,
                    ),
                ]
            }
            Section::Vim => vec![
                toggle(
                    &["vim"],
                    "Vim mode",
                    "Press i to type and Esc to go back. Ctrl Alt V turns it on and off at any time.",
                    cx,
                ),
                row(
                    &["vim_keys"],
                    "Your keys",
                    "Brings them with their options from the editors you have here.",
                    vim_sources(cx),
                ),
                toggle(
                    &["vim_hints"],
                    "Show what comes next",
                    "After a short wait, a list of the keys that can follow.",
                    cx,
                ),
                toggle(
                    &["vim_menu"],
                    "Menu behind the leader key",
                    "Files, Git, the agent and the rest of EditAR, for example leader then g.",
                    cx,
                ),
                row(
                    &["vim_leader"],
                    "Leader key",
                    "",
                    segmented(
                        "vim_leader",
                        [
                            ("Space", json!("space")),
                            ("Comma", json!(",")),
                            ("Backslash", json!("\\")),
                        ],
                        cx,
                    ),
                ),
                toggle(
                    &["vim_ctrl_keys"],
                    "Ctrl keys as in Vim",
                    "Ctrl D, U, F, B, V, R, A, X, O, I and W while you are not typing. Turn it off to keep the ones of EditAR.",
                    cx,
                ),
                row(
                    &["vim_clipboard"],
                    "System clipboard",
                    "Deleting does not replace what you copied unless you choose Always.",
                    segmented(
                        "vim_clipboard",
                        [
                            ("What I copy", json!("Yank")),
                            ("Always", json!("Always")),
                            ("Never", json!("Never")),
                        ],
                        cx,
                    ),
                ),
                toggle(
                    &["vim_smartcase"],
                    "Smart case",
                    "Searches ignore upper case until you type one.",
                    cx,
                ),
                row(
                    &["line_numbers"],
                    "Line numbers",
                    "Relative makes it easy to see how far to jump.",
                    segmented("line_numbers", same(["On", "Relative", "Off"]), cx),
                ),
            ],
            Section::Editor => vec![
                toggle(
                    &["inlay_hints"],
                    "Inlay hints",
                    "Types and parameter names inside the code, when the language server knows them.",
                    cx,
                ),
                toggle(
                    &["code_lens"],
                    "References next to functions",
                    "How many places use each function or type, when the language server knows. Press it to see them.",
                    cx,
                ),
                toggle(
                    &["linked_tags"],
                    "Edit both tags at once",
                    "Changes the closing HTML or JSX tag while you edit the opening one.",
                    cx,
                ),
                toggle(
                    &["highlight_word"],
                    "Mark the same word",
                    "Softly marks where else the word at the cursor, or the selected text, appears.",
                    cx,
                ),
                toggle(
                    &["inline_values"],
                    "Values while debugging",
                    "The value of each variable next to the code while a program is paused.",
                    cx,
                ),
                toggle(
                    &["semantic_colors"],
                    "Precise colors",
                    "The language server tells types, functions and constants apart.",
                    cx,
                ),
                toggle(
                    &["sticky_scroll"],
                    "Sticky scroll",
                    "Keeps the class, method or block you are in at the top.",
                    cx,
                ),
                row(
                    &["sticky_lines"],
                    "Sticky lines",
                    "The most it can pin.",
                    number("sticky_lines", (1..=10).collect(), "", cx),
                ),
                row(
                    &["line_numbers"],
                    "Line numbers",
                    "Relative counts from the cursor.",
                    segmented("line_numbers", same(["On", "Relative", "Off"]), cx),
                ),
                row(
                    &["cursor_style"],
                    "Cursor",
                    "",
                    segmented("cursor_style", same(["Bar", "Block", "Underline"]), cx),
                ),
                toggle(&["cursor_blink"], "Blinking cursor", "", cx),
                toggle(&["active_line"], "Highlight the current line", "", cx),
                toggle(&["match_brackets"], "Highlight matching brackets", "", cx),
                toggle(
                    &["rainbow_brackets"],
                    "Rainbow brackets",
                    "A color for each level of nesting.",
                    cx,
                ),
                toggle(
                    &["smart_comments"],
                    "Stand out TODO comments",
                    "TODO, FIXME, HACK, NOTE and similar get their own color.",
                    cx,
                ),
                toggle(
                    &["minimap"],
                    "Minimap",
                    "A small view of the whole file next to the scroll bar.",
                    cx,
                ),
                toggle(
                    &["indent_guides"],
                    "Indent guides",
                    "Vertical lines for each indentation level.",
                    cx,
                ),
                row(
                    &["indent"],
                    "Indentation",
                    "For new files. Existing ones keep what they use.",
                    segmented("indent", same(["2 spaces", "4 spaces", "Tabs"]), cx),
                ),
                toggle(
                    &["editorconfig"],
                    "Follow .editorconfig",
                    "Indentation, line endings and spaces from the project win over these settings.",
                    cx,
                ),
                toggle(
                    &["auto_close"],
                    "Auto close",
                    "Adds the closing bracket, quote or HTML tag while you type.",
                    cx,
                ),
                toggle(
                    &["autocomplete"],
                    "Suggestions while typing",
                    "When off, the shortcut still opens them.",
                    cx,
                ),
                toggle(
                    &["hover_info"],
                    "Information on hover",
                    "Types and documentation of what is under the pointer.",
                    cx,
                ),
                row(
                    &["package_manager"],
                    "Package manager",
                    "For JavaScript projects. Those with a lock file of pnpm, bun, yarn or deno keep their own. Automatic asks once per project when in doubt.",
                    package_managers(cx),
                ),
                row(
                    &["auto_save"],
                    "Auto save",
                    "Files that changed on disk are never overwritten.",
                    segmented(
                        "auto_save",
                        same(["Off", "After a delay", "On focus change"]),
                        cx,
                    ),
                ),
                toggle(
                    &["format_on_save"],
                    "Format on save",
                    "Uses the formatter you chose in Language servers, or the language server of the file.",
                    cx,
                ),
                toggle(
                    &["trim_on_save"],
                    "Trim spaces on save",
                    "Removes spaces at the end of each line.",
                    cx,
                ),
                toggle(
                    &["final_newline"],
                    "End files with a new line",
                    "Added on save when missing.",
                    cx,
                ),
                toggle(
                    &["markdown_preview"],
                    "Open Markdown as a preview",
                    "You can switch to the text and back.",
                    cx,
                ),
                toggle(
                    &["hide_secrets"],
                    "Hide secrets in .env files",
                    "Covers passwords, keys and tokens in the text view too.",
                    cx,
                ),
                toggle(
                    &["form_view"],
                    "Open settings files as forms",
                    ".env, JSON, YAML and TOML. You can switch to the text and back.",
                    cx,
                ),
                toggle(
                    &["log_view"],
                    "Open logs as a list",
                    "Groups each error with its stack trace. You can switch to the raw text.",
                    cx,
                ),
                toggle(
                    &["api_client"],
                    "API client",
                    "Send HTTP requests from the side bar, below source control.",
                    cx,
                ),
                toggle(
                    &["api_hide_secrets"],
                    "Hide secrets in the API client",
                    "Covers passwords, keys and tokens in requests and responses. Each request and each response has its own eye to show them.",
                    cx,
                ),
            ],
            Section::Git => {
                let fetch = [
                    ("Off", json!(0)),
                    ("1 min", json!(1)),
                    ("5 min", json!(5)),
                    ("15 min", json!(15)),
                ];
                let remotes = [("All remotes", json!(true)), ("Only origin", json!(false))];
                let dates = [
                    ("Relative", json!("Relative")),
                    ("Absolute", json!("Absolute")),
                ];
                let branches = [("All", json!("All")), ("Current", json!("Current"))];
                let limits = [
                    ("2k", json!(2000)),
                    ("20k", json!(20000)),
                    ("100k", json!(100000)),
                ];
                vec![
                    row(
                        &["git_auto_fetch"],
                        "Fetch automatically",
                        "Checks the remote in the background while a project is open.",
                        segmented("git_auto_fetch", fetch, cx),
                    ),
                    row(
                        &["git_fetch_all"],
                        "Fetch from",
                        "Used by the Fetch button and by automatic fetching.",
                        segmented("git_fetch_all", remotes, cx),
                    ),
                    toggle(
                        &["git_fetch_prune"],
                        "Prune on fetch",
                        "Forget remote branches that no longer exist.",
                        cx,
                    ),
                    toggle(
                        &["inline_blame"],
                        "Inline blame",
                        "Shows who last changed the current line. Rest the pointer on it for details.",
                        cx,
                    ),
                    toggle(
                        &["git_avatars"],
                        "Author pictures",
                        "Looks up commit emails on GitHub, only for repositories hosted there.",
                        cx,
                    ),
                    row(
                        &["inner_repos"],
                        "Repositories in subfolders",
                        "How many levels down to look for them. 0 turns it off.",
                        number("inner_repos", vec![0, 1, 2, 3, 4], "", cx),
                    ),
                    toggle(
                        &["git_tree"],
                        "Changes as a tree",
                        "Groups changed files by folder in source control.",
                        cx,
                    ),
                    row(
                        &["git_dates"],
                        "Dates in the graph",
                        "",
                        segmented("git_dates", dates, cx),
                    ),
                    row(
                        &["git_graph_branches"],
                        "Branches in the graph",
                        "What a new graph starts with.",
                        segmented("git_graph_branches", branches, cx),
                    ),
                    toggle(
                        &["git_graph_remotes"],
                        "Remote branches",
                        "Include them in the graph.",
                        cx,
                    ),
                    toggle(
                        &["git_graph_tags"],
                        "Tags",
                        "Include them in the graph.",
                        cx,
                    ),
                    row(
                        &["git_graph_limit"],
                        "Commits to load",
                        "More commits take longer to open.",
                        segmented("git_graph_limit", limits, cx),
                    ),
                ]
            }
            Section::Terminal => {
                let shells = crate::terminal::shells(cx);
                let chosen = settings::text("terminal_shell", cx);
                let label = shells
                    .iter()
                    .find(|shell| shell.program == chosen)
                    .map_or("Same as the system".to_string(), |shell| shell.name.clone());
                let system = SelectOption::new("Same as the system")
                    .selected(chosen.is_empty())
                    .on_select(|_, cx| settings::set("terminal_shell", json!(""), cx));
                let options = shells.into_iter().map(|shell| {
                    let program = shell.program.clone();
                    SelectOption::new(shell.name)
                        .detail(shell.program.clone())
                        .selected(shell.program == chosen)
                        .on_select(move |_, cx| settings::set("terminal_shell", json!(program), cx))
                });
                vec![
                    row(
                        &["terminal_shell"],
                        "Shell",
                        "For new terminals.",
                        Select::new("terminal_shell", label)
                            .icon(IconName::Terminal)
                            .size(ButtonSize::Compact)
                            .option(system)
                            .options(options)
                            .into_any_element(),
                    ),
                    row(
                        &["terminal_scrollback"],
                        "Lines to remember",
                        "For new terminals.",
                        segmented(
                            "terminal_scrollback",
                            [
                                ("2k", json!(2000)),
                                ("10k", json!(10000)),
                                ("50k", json!(50000)),
                            ],
                            cx,
                        ),
                    ),
                    toggle(
                        &["terminal_copy_on_select"],
                        "Copy on select",
                        "Puts selected text in the clipboard.",
                        cx,
                    ),
                    row(
                        &["docker"],
                        "Docker",
                        "Auto shows its panel when Docker is installed.",
                        segmented("docker", same(["Auto", "On", "Off"]), cx),
                    ),
                ]
            }
            Section::Agent => self.agent_rows(cx),
            Section::Servers => self.server_rows(cx),
            Section::About => {
                let open = Button::new("open-settings-file", "Open")
                    .size(ButtonSize::Compact)
                    .on_click(|_, window, cx| {
                        act(window, cx, |workspace, window, cx| {
                            workspace.open_settings_file(window, cx)
                        })
                    });
                let offer = |id: &'static str, label: &'static str, default: bool| {
                    Button::new(id, label).size(ButtonSize::Compact).on_click(
                        move |_, window, cx| {
                            let outcome = crate::desktop::register(default);
                            let failed = outcome.is_err();
                            let text = match outcome {
                                Err(error) => format!("It could not be done: {error}"),
                                Ok(()) if default => "Code files now open with EditAR".into(),
                                Ok(()) => "EditAR now appears in “Open with” for code files".into(),
                            };
                            act(window, cx, move |workspace, _, cx| {
                                workspace.toast(text, failed, cx)
                            });
                            cx.refresh_windows();
                        },
                    )
                };
                let updates = cx.global::<updates::Updates>();
                let known = updates.status.clone();
                let act_now = match &known {
                    updates::Status::Available(_) | updates::Status::Failed(..) => {
                        let label = if updates.install.can_update() {
                            "Update and restart"
                        } else {
                            "Open the download page"
                        };
                        Button::new("update-install", label)
                            .icon(IconName::Download)
                            .style(ButtonStyle::Filled)
                            .on_click(|_, window, cx| {
                                act(window, cx, |workspace, window, cx| {
                                    workspace.start_update(window, cx)
                                })
                            })
                    }
                    _ => Button::new("update-check", "Check for updates")
                        .icon(IconName::Refresh)
                        .disabled(matches!(
                            known,
                            updates::Status::Checking
                                | updates::Status::Downloading(..)
                                | updates::Status::Restarting(_)
                        ))
                        .on_click(|_, _, cx| updates::check(true, cx)),
                };
                let mut update = row(
                    &["update", "new version"],
                    "Updates",
                    "",
                    act_now.size(ButtonSize::Compact).into_any_element(),
                );
                update.detail = updates.describe().into();
                #[cfg(unix)]
                let command = (!ui::DEV && crate::os::on_path("editar").is_none()).then(|| {
                    row(
                        &["command", "terminal", "cli"],
                        "The editar command",
                        "Opens files and folders from any terminal: editar .",
                        Button::new("link-command", "Install the command")
                            .size(ButtonSize::Compact)
                            .on_click(|_, window, cx| {
                                let made = crate::desktop::link();
                                let failed = made.is_err();
                                let text = made.map_or_else(
                                    |error| format!("The command was not installed: {error}"),
                                    |place| {
                                        format!(
                                            "Installed in {}. Open a new terminal to use it",
                                            place.display()
                                        )
                                    },
                                );
                                act(window, cx, move |workspace, _, cx| {
                                    workspace.toast(text, failed, cx)
                                });
                            })
                            .into_any_element(),
                    )
                });
                #[cfg(windows)]
                let command = None;
                let system = crate::desktop::is_available().then(|| {
                    row(
                        &["system", "default", "open with"],
                        "Open code from your file manager",
                        "Offers EditAR for more than 80 kinds of file. As the default it also opens them on double click, except HTML, SVG and CSV.",
                        h_flex().gap_2().child(offer("system-offer", "Add to “Open with”", false)).child(offer("system-default", "Make default", true)).into_any_element(),
                    )
                });
                let mut rows = vec![
                    row(
                        &["version"],
                        "Version",
                        ui::NAME,
                        Label::new(env!("CARGO_PKG_VERSION"))
                            .mono()
                            .into_any_element(),
                    ),
                    row(
                        &["file"],
                        "settings.json",
                        "Custom agents and language servers are added here.",
                        open.into_any_element(),
                    ),
                    row(
                        &["vscode", "import"],
                        "Import from VS Code, Zed or JetBrains",
                        "Brings settings, theme, shortcuts, language servers and formatters. You can undo it.",
                        Button::new("import-vscode", "Import…")
                            .icon(IconName::Download)
                            .size(ButtonSize::Compact)
                            .on_click(|_, window, cx| {
                                act(window, cx, |workspace, window, cx| {
                                    workspace.open_import(None, window, cx)
                                })
                            })
                            .into_any_element(),
                    ),
                    row(
                        &["reset"],
                        "Reset everything",
                        "Every setting, the layout and the shortcuts go back to how EditAR came. Your projects and API requests stay.",
                        Button::new("reset-everything", "Reset everything")
                            .icon(IconName::RotateCcw)
                            .size(ButtonSize::Compact)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.reset_everything(window, cx)
                                }),
                            )
                            .into_any_element(),
                    ),
                ];
                rows.splice(1..1, [update, toggle(&["updates"], "Look for updates", "When EditAR starts and every few hours. It only asks GitHub for the latest version.", cx), toggle(&["crash_reports"], "Ask after a crash", "Offers to open a GitHub issue with the error. You read it and send it yourself: EditAR never sends anything.", cx)].into_iter().chain(command).chain(system));
                rows.push(row(
                    &["source", "github", "license", "mit"],
                    "Source code",
                    "EditAR is free and open source, under the MIT license.",
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("about-source", "GitHub")
                                .icon(IconName::ExternalLink)
                                .size(ButtonSize::Compact)
                                .on_click(|_, _, cx| cx.open_url(updates::PAGE)),
                        )
                        .child(
                            Button::new("about-issue", "Report a problem")
                                .size(ButtonSize::Compact)
                                .on_click(|_, _, cx| {
                                    cx.open_url(&format!("{}/issues/new", updates::PAGE))
                                }),
                        )
                        .into_any_element(),
                ));
                rows
            }
            Section::Services => vec![row(
                &["mcp"],
                "Services for the agent",
                "Connect Playwright, Sentry, Notion or anything else with MCP.",
                Button::new("services-open", "Open")
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|this, _, _, cx| this.show(Section::Services, cx)))
                    .into_any_element(),
            )],
            Section::Commands => vec![row(
                &["custom_commands"],
                "Custom commands",
                "Run something in a terminal or in the background, ask the agent, open a link or chain EditAR commands.",
                Button::new("commands-open", "Open")
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|this, _, _, cx| this.show(Section::Commands, cx)))
                    .into_any_element(),
            )],
            Section::Keyboard => Vec::new(),
        }
    }

    fn reset_everything(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            "Reset every setting?",
            Some("This includes shortcuts, custom agents and language servers. The current file is kept as settings.backup.json."),
            &["Reset everything", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| {
                    settings::reset_all(cx);
                    keymap::refresh(cx);
                    this.shortcuts = shortcuts(cx);
                    act(window, cx, |workspace, window, cx| {
                        workspace.reset_layout(window, cx)
                    });
                })
                .ok();
            }
        })
        .detach();
    }

    fn model_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let agent = self.agent.clone();
        let choices = agent.read(cx).settings(cx);
        if choices.is_empty() {
            let connecting = agent.read(cx).is_connecting();
            let ready = agents::state(&settings::text("agent", cx), cx) == agents::Install::Ready;
            let button = Button::new(
                "agent-connect-now",
                if connecting {
                    "Connecting…"
                } else {
                    "Connect"
                },
            )
            .size(ButtonSize::Compact)
            .disabled(connecting || !ready)
            .on_click(move |_, _, cx| agent.update(cx, |agent, cx| agent.connect(cx)));
            return vec![Row {
                keys: &["model", "reasoning", "effort", "mode"],
                label: "Model, reasoning and mode".into(),
                detail: "The agent tells EditAR which ones it has. Connect to choose them.".into(),
                control: button.into_any_element(),
                stacked: false,
            }];
        }
        choices
            .into_iter()
            .map(|choice| {
                let label = choice
                    .options
                    .iter()
                    .find(|(value, _)| *value == choice.current)
                    .map_or("Choose".into(), |(_, label)| label.clone());
                let at = choice.at;
                let reset = agent.clone();
                let options = choice.options.into_iter().map(|(value, label)| {
                    let agent = agent.clone();
                    SelectOption::new(label)
                        .selected(value == choice.current)
                        .on_select(move |_, cx| {
                            let value = value.clone();
                            agent.update(cx, |agent, cx| agent.set_default(at, Some(value), cx))
                        })
                });
                let control = h_flex()
                    .gap_1()
                    .when(choice.saved, |this| {
                        this.child(
                            IconButton::new(("agent-default-reset", at), IconName::RotateCcw)
                                .size(ButtonSize::Compact)
                                .tooltip("Let the agent decide")
                                .on_click(move |_, _, cx| {
                                    reset.update(cx, |agent, cx| agent.set_default(at, None, cx))
                                }),
                        )
                    })
                    .child(
                        Select::new(("agent-default", at), label)
                            .size(ButtonSize::Compact)
                            .options(options),
                    );
                Row {
                    keys: &["model", "reasoning", "effort", "mode"],
                    label: choice.name,
                    detail: if choice.saved {
                        "Used in every new chat.".into()
                    } else {
                        "What the agent uses now. Choose one to keep it for every new chat.".into()
                    },
                    control: control.into_any_element(),
                    stacked: false,
                }
            })
            .collect()
    }

    fn agent_master(&self, cx: &App) -> Row {
        Row {
            keys: &["ai"],
            label: "AI features".into(),
            detail: "Turn off to hide the agent and everything that mentions it.".into(),
            control: Switch::new("ai", settings::flag("ai", cx))
                .on_click(|_, _, cx| settings::toggle("ai", cx))
                .into_any_element(),
            stacked: false,
        }
    }

    fn agent_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = vec![self.agent_master(cx)];
        if settings::flag("ai", cx) {
            let offers = self.agent_offers(cx).into_iter();
            rows.extend(offers.map(|offer| offer.row(&["agents"])));
            rows.extend(self.model_rows(cx));
            rows.extend(self.help_rows(cx));
            rows.extend(self.chat_rows(cx));
        }
        rows
    }

    fn agent_offers(&self, cx: &mut Context<Self>) -> Vec<Offer> {
        catalog::check(cx);
        let current = settings::text("agent", cx);
        let mut out: Vec<_> = agents::names(cx)
            .into_iter()
            .map(|name| {
                let selected = name == current;
                let install = agents::state(&name, cx);
                let ready = install == agents::Install::Ready;
                let state = match &install {
                    agents::Install::Ready if selected => ("In use", Color::Success),
                    agents::Install::Ready => ("Ready", Color::Muted),
                    agents::Install::Running => ("Installing…", Color::Accent),
                    agents::Install::Removing => ("Removing…", Color::Muted),
                    agents::Install::Missing if agents::needs_adapter(&name) => {
                        ("Adapter needed", Color::Warning)
                    }
                    agents::Install::Missing => ("Not installed", Color::Placeholder),
                    agents::Install::Failed(_) => ("Failed", Color::Danger),
                };
                let failure = match &install {
                    agents::Install::Failed(error) => {
                        Some(error.lines().last().unwrap_or_default().to_string().into())
                    }
                    _ => None,
                };
                let (picked, installed, removed) = (name.clone(), name.clone(), name.clone());
                let busy = agents::is_busy(&name, cx);
                let newer = catalog::newer(&name);
                let ours =
                    (agents::is_known(&name) || newer.is_some()) && agents::is_managed(&name, cx);
                let id = |what: &str| SharedString::from(format!("{what}-{name}"));
                let control = h_flex()
                    .gap_1p5()
                    .when(ours, |this| {
                        let fetch = move |cx: &mut App| agents::install(&installed, cx);
                        this.child(if ready && newer.is_none() {
                            IconButton::new(id("install"), IconName::Refresh)
                                .size(ButtonSize::Compact)
                                .disabled(busy)
                                .tooltip("Update")
                                .on_click(move |_, _, cx| fetch(cx))
                                .into_any_element()
                        } else {
                            let label = match newer {
                                Some(version) => format!("Update to {version}"),
                                None if agents::needs_adapter(&name) => "Install adapter".into(),
                                None => "Install".into(),
                            };
                            Button::new(id("install"), label)
                                .icon(IconName::Download)
                                .size(ButtonSize::Compact)
                                .disabled(busy)
                                .on_click(move |_, _, cx| fetch(cx))
                                .into_any_element()
                        })
                    })
                    .when(agents::is_downloaded(&name, cx), |this| {
                        this.child(
                            IconButton::new(id("remove"), IconName::Trash)
                                .size(ButtonSize::Compact)
                                .disabled(busy)
                                .tooltip("Disconnect and delete the download")
                                .on_click(move |_, window, cx| {
                                    agents::ask_remove(removed.clone(), window, cx)
                                }),
                        )
                    })
                    .when(ready && !selected, |this| {
                        this.child(
                            Button::new(id("use"), "Use")
                                .size(ButtonSize::Compact)
                                .on_click(move |_, _, cx| {
                                    settings::set("agent", json!(picked), cx)
                                }),
                        )
                    });
                Offer {
                    group: if ready {
                        Group::Installed
                    } else {
                        Group::Suggested
                    },
                    detail: agents::describe(&name, cx).into(),
                    name: name.into(),
                    failure,
                    state,
                    control: control.into_any_element(),
                }
            })
            .collect();
        out.sort_by_key(|offer| offer.state.0 != "In use");
        out
    }

    fn help_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = Vec::new();
        let (detail, control) = crate::copilot::render(cx);
        rows.push(Row { keys: &["ai_completion"], label: "Complete code with AI".into(), detail: format!("Grey text while you type. Tab accepts it, {} Right only a word, Escape hides it. It sends the file you are in to GitHub, never files with secrets.", if cfg!(target_os = "macos") { "Option" } else { "Ctrl" }).into(), control: segmented("ai_completion", same(["On", "When I ask", "Off"]), cx), stacked: false });
        if crate::copilot::is_on(cx) {
            rows.push(Row {
                keys: &["ai_completion"],
                label: crate::copilot::AGENT.into(),
                detail: detail.into(),
                control,
                stacked: false,
            });
        }
        rows.extend([
            Row { keys: &["proactive"], label: "Act on its own".into(), detail: "When you save a change that breaks other files, it fixes them while you keep working. It never touches the file you are in or files with unsaved changes, and you can undo everything. Uses your agent account.".into(), control: segmented("proactive", same(["On", "Ask first", "Off"]), cx), stacked: false },
            Row { keys: &["proactive_ideas"], label: "Warn about real bugs".into(), detail: "Now and then it reviews what you just saved, and only speaks if it is sure.".into(), control: Switch::new("proactive_ideas", settings::flag("proactive_ideas", cx)).on_click(|_, _, cx| settings::toggle("proactive_ideas", cx)).into_any_element(), stacked: false },
            Row { keys: &["proactive_limit"], label: "Most times per hour".into(), detail: "How often it can start on its own.".into(), control: number("proactive_limit", vec![3, 6, 12, 30, 60], "", cx), stacked: false },
        ]);
        rows
    }

    fn chat_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let switches: [(&'static [&'static str; 1], &'static str, &'static str); 7] = [
            (
                &["agent_tools"],
                "Let the agent use EditAR",
                "It can see open tabs and problems, open files, run commands in the terminal, send API requests and more. What changes something follows the permissions of the agent. Used from the next chat on.",
            ),
            (
                &["agent_connect"],
                "Connect when the panel opens",
                "Loads models, modes and past chats before you type.",
            ),
            (
                &["agent_share_file"],
                "Share the open file",
                "New windows start with the file and selection attached to your message.",
            ),
            (
                &["agent_thoughts"],
                "Show reasoning",
                "Keeps what the agent thinks unfolded in new messages.",
            ),
            (
                &["agent_tests"],
                "Test what it changes",
                "When it finishes, runs only the tests that use the files it changed and shows the result next to them.",
            ),
            (
                &["agent_notify"],
                "Notices",
                "Tells you when it finishes or needs approval and the panel is hidden.",
            ),
            (
                &["agent_summary"],
                "Summary next to the chat",
                "At full width, shows the project, the plan, the changes and the previous chats.",
            ),
        ];
        let rows = switches.into_iter().map(|(keys, label, detail)| Row {
            keys,
            label: label.into(),
            detail: detail.into(),
            control: Switch::new(keys[0], settings::flag(keys[0], cx))
                .on_click(move |_, _, cx| settings::toggle(keys[0], cx))
                .into_any_element(),
            stacked: false,
        });
        rows.collect()
    }

    fn render_agent(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let master = render_row(self.agent_master(cx), cx);
        if !settings::flag("ai", cx) {
            return v_flex().w_full().child(master);
        }
        let control = ["Agents", "Chat", "While you code"]
            .into_iter()
            .fold(SegmentedControl::new("agent-page"), |control, label| {
                control.option(label, None)
            })
            .selected(self.page)
            .on_select(cx.processor(|this, ix: usize, _, cx| {
                this.page = ix;
                cx.notify();
            }));
        let (mut cards, rows) = (
            Vec::new(),
            match self.page {
                0 => self.model_rows(cx),
                1 => self.chat_rows(cx),
                _ => self.help_rows(cx),
            },
        );
        if self.page == 0 {
            let (ready, rest): (Vec<_>, Vec<_>) = self
                .agent_offers(cx)
                .into_iter()
                .partition(|offer| offer.group == Group::Installed);
            cards.extend(render_card(
                "Installed",
                "Choose the one the side panel talks to.",
                ready,
                cx,
            ));
            cards.extend(render_card(
                "Available",
                "Install one to use it with your own account.",
                rest,
                cx,
            ));
        }
        let rows: Vec<_> = rows.into_iter().map(|row| render_row(row, cx)).collect();
        v_flex()
            .w_full()
            .gap_6()
            .child(master)
            .child(
                h_flex()
                    .w_full()
                    .child(h_flex().child(control))
                    .child(div().flex_1())
                    .when(self.page == 0, |this| {
                        this.child(
                            Button::new("agent-catalog", "Find more")
                                .icon(IconName::Search)
                                .size(ButtonSize::Compact)
                                .tooltip("More agents from the open registry of the Agent Client Protocol")
                                .on_click(|_, window, cx| {
                                    act(window, cx, |workspace, window, cx| {
                                        workspace.open_agents(window, cx)
                                    })
                                }),
                        )
                    }),
            )
            .children(cards)
            .child(
                v_flex()
                    .w_full()
                    .when(self.page == 0, |this| {
                        let name = settings::text("agent", cx);
                        this.child(Label::new(format!("Options of {name}")).semibold())
                    })
                    .when(self.page > 0, |this| {
                        this.border_t_1().border_color(colors.border_variant)
                    })
                    .children(rows),
            )
    }

    fn server_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = self.memory_rows(cx);
        rows.extend(self.offers(cx).into_iter().map(|offer| {
            let keys = match offer.group {
                Group::Installed | Group::Suggested => &["servers", "lsp"][..],
                Group::Formatter => &["tools", "formatter"],
                Group::Linter => &["tools", "linter"],
            };
            offer.row(keys)
        }));
        rows
    }

    fn memory_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let idle = number("idle_servers", vec![0, 5, 10, 30, 60], " min", cx);
        let live = number("live_projects", vec![1, 2, 3, 5, 10], "", cx);
        vec![
            Row { keys: &["live_projects", "memory"], label: "Projects with servers running".into(), detail: "When a folder holds many projects, only the last ones you used keep their language servers. The rest start again when you go back.".into(), control: live, stacked: false },
            Row { keys: &["idle_servers", "memory"], label: "Stop servers you are not using".into(), detail: "After closing the last file of their language. They start again on their own. 0 keeps them running.".into(), control: idle, stacked: false },
            Row {
                keys: &["idle_background", "memory"],
                label: "Also when EditAR is in the background".into(),
                detail: "After three times that long. Coming back takes a few seconds in big projects.".into(),
                control: Switch::new("idle_background", settings::flag("idle_background", cx)).on_click(|_, _, cx| settings::toggle("idle_background", cx)).into_any_element(),
                stacked: false,
            },
        ]
    }

    fn gear(id: impl Into<gpui::ElementId>, name: String, cx: &mut Context<Self>) -> AnyElement {
        IconButton::new(id, IconName::Settings)
            .size(ButtonSize::Compact)
            .tooltip("Configure")
            .on_click(cx.listener(move |this, _, _, cx| this.configure(name.clone(), cx)))
            .into_any_element()
    }

    pub fn configure(&mut self, name: String, cx: &mut Context<Self>) {
        let title = named(&name)
            .map(|tool| tool.title.to_string())
            .or_else(|| {
                SERVERS
                    .iter()
                    .find(|def| def.registry == name)
                    .map(|def| def.name.to_string())
            })
            .unwrap_or_else(|| name.clone());
        let lsp = self.lsp.clone();
        self.options = Some(cx.new(|cx| OptionsView::new(name, title.into(), lsp, cx)));
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.search.update(cx, |search, cx| search.clear(cx));
        cx.notify();
    }

    fn offers(&self, cx: &mut Context<Self>) -> Vec<Offer> {
        let overrides = settings::get("servers", cx);
        let view = self.lsp.clone();
        let lsp = view.as_ref().map(|lsp| lsp.read(cx));
        let running = lsp.map(|lsp| lsp.running()).unwrap_or_default();
        let installing = lsp.and_then(|lsp| lsp.installing.clone());
        let working: Vec<_> = lsp
            .map(|lsp| lsp.progress())
            .unwrap_or_default()
            .into_iter()
            .map(|one| one.server)
            .collect();
        let failed = |name: &str, cx: &App| {
            view.as_ref()
                .and_then(|lsp| lsp.read(cx).failure(name).cloned())
        };
        let known = SERVERS.iter().map(|def| {
            let failure = failed(def.name, cx);
            let ready = def.is_installed()
                && (failure.is_none()
                    || crate::language::store::command_of(def.registry).is_some());
            (
                def.name.to_string(),
                def.registry.to_string(),
                def.languages
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>(),
                failure,
                ready,
                Some(def),
            )
        });
        let extras = crate::language::store::extras()
            .into_iter()
            .map(|(name, languages)| {
                (
                    name.clone(),
                    name.clone(),
                    languages,
                    failed(&name, cx),
                    true,
                    None,
                )
            });
        let all: Vec<_> = known.chain(extras).collect();
        let mut out: Vec<Offer> =
            all.into_iter()
                .enumerate()
                .map(|(ix, (name, registry, languages, failure, ready, def))| {
                    let enabled = overrides[&name] != json!(false);
                    let up = running
                        .iter()
                        .any(|(other, ready)| other.as_ref() == name && *ready);
                    let state = match () {
                        _ if !ready => ("Not installed", Color::Placeholder),
                        _ if !enabled => ("Off", Color::Placeholder),
                        _ if failure.is_some() => ("Stopped", Color::Danger),
                        _ if working.iter().any(|one| one.as_ref() == name) => {
                            ("Working…", Color::Accent)
                        }
                        _ if up => ("Running", Color::Success),
                        _ => ("Ready", Color::Muted),
                    };
                    let control = if let (false, Some(def)) = (ready, def) {
                        let busy = installing.is_some();
                        let now = installing.as_ref().is_some_and(|one| one.as_ref() == name);
                        let target = self.lsp.clone();
                        Button::new(("install", ix), if now { "Installing…" } else { "Install" })
                            .icon(IconName::Download)
                            .size(ButtonSize::Compact)
                            .disabled(busy || target.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(lsp) = &target {
                                    lsp.update(cx, |lsp, cx| lsp.install(def, cx));
                                }
                            })
                            .into_any_element()
                    } else {
                        let (toggled, removed) = (name.clone(), registry.clone());
                        h_flex()
                            .gap_1()
                            .child(Self::gear(("server-gear", ix), registry.clone(), cx))
                            .child(if crate::language::store::command_of(&registry).is_some() {
                                IconButton::new(("server-remove", ix), IconName::Trash)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        crate::language::store::remove(&removed);
                                        this.restart_servers(cx);
                                    }))
                                    .into_any_element()
                            } else {
                                div().w(rems_from_px(20.)).into_any_element()
                            })
                            .child(div().pl_2().child(
                                Switch::new(("server", ix), enabled).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let mut servers = settings::get("servers", cx);
                                        if !servers.is_object() {
                                            servers = json!({});
                                        }
                                        if enabled {
                                            servers[&toggled] = json!(false);
                                        } else if let Some(servers) = servers.as_object_mut() {
                                            servers.remove(&toggled);
                                        }
                                        settings::set("servers", servers, cx);
                                        this.restart_servers(cx);
                                    },
                                )),
                            ))
                            .into_any_element()
                    };
                    Offer {
                        group: if ready {
                            Group::Installed
                        } else {
                            Group::Suggested
                        },
                        name: name.into(),
                        detail: options::languages(&languages).into(),
                        failure: failure.filter(|_| ready && enabled).map(Into::into),
                        state,
                        control,
                    }
                })
                .collect();
        out.sort_by_key(|offer| {
            (
                match offer.state.0 {
                    "Stopped" => 0,
                    "Running" | "Working…" => 1,
                    "Ready" => 2,
                    _ => 3,
                },
                offer.name.to_lowercase(),
            )
        });
        out.extend(self.tool_offers(cx));
        out
    }

    fn restart_servers(&self, cx: &mut Context<Self>) {
        if let Some(lsp) = &self.lsp {
            lsp.update(cx, |lsp, cx| lsp.restart(cx));
        }
        cx.notify();
    }

    fn tool_offers(&self, cx: &mut Context<Self>) -> Vec<Offer> {
        let root = self.lsp.as_ref().map(|lsp| lsp.read(cx).root.clone());
        let chosen = settings::get("tools", cx);
        let mut out: Vec<_> = TOOLS
            .iter()
            .enumerate()
            .map(|(ix, tool)| {
                let ready = tool.is_ready(root.as_deref());
                let languages = strings(&chosen[tool.name]).unwrap_or_default();
                let on = !languages.is_empty();
                let busy = self.adding == Some(tool.name);
                let file = root.as_deref().and_then(|root| tool.config(root));
                let detail = options::languages(&if on {
                    languages
                } else {
                    tool.languages.iter().map(|id| id.to_string()).collect()
                });
                let detail = file.map_or(detail.clone(), |file| format!("{detail} · uses {file}"));
                let state = if !ready {
                    ("Not installed", Color::Placeholder)
                } else if on {
                    ("On", Color::Success)
                } else {
                    ("Off", Color::Placeholder)
                };
                let switch =
                    Switch::new(("tool", ix), on).on_click(cx.listener(move |this, _, _, cx| {
                        let mut all = settings::get("tools", cx);
                        if !on && !tool.lint {
                            for (_, languages) in all
                                .as_object_mut()
                                .into_iter()
                                .flatten()
                                .filter(|(name, _)| named(name).is_none_or(|other| !other.lint))
                            {
                                if let Some(languages) = languages.as_array_mut() {
                                    languages
                                        .retain(|one| !tool.languages.iter().any(|id| one == id));
                                }
                            }
                        }
                        all[tool.name] = if on { json!([]) } else { json!(tool.languages) };
                        settings::set("tools", all, cx);
                        if tool.lint {
                            this.restart_servers(cx);
                        }
                    }));
                let control = if ready || on {
                    h_flex()
                        .gap_1()
                        .when(!tool.flags.is_empty(), |this| {
                            this.child(Self::gear(("tool-gear", ix), tool.name.into(), cx))
                        })
                        .when(!ready, |this| {
                            this.child(
                                Button::new(
                                    ("tool-install", ix),
                                    if busy { "Installing…" } else { "Install" },
                                )
                                .icon(IconName::Download)
                                .size(ButtonSize::Compact)
                                .disabled(self.adding.is_some())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.add_tool(tool, window, cx),
                                )),
                            )
                        })
                        .child(div().pl_2().child(switch))
                        .into_any_element()
                } else {
                    Button::new(
                        ("tool-install", ix),
                        if busy { "Installing…" } else { "Install" },
                    )
                    .icon(IconName::Download)
                    .size(ButtonSize::Compact)
                    .disabled(self.adding.is_some())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.add_tool(tool, window, cx)),
                    )
                    .into_any_element()
                };
                Offer {
                    group: if tool.lint {
                        Group::Linter
                    } else {
                        Group::Formatter
                    },
                    name: tool.title.into(),
                    detail: detail.into(),
                    failure: None,
                    state,
                    control,
                }
            })
            .collect();
        out.sort_by_key(|offer| match offer.state.0 {
            "On" => 0,
            "Off" => 1,
            _ => 2,
        });
        out
    }

    fn render_servers(&self, cx: &mut Context<Self>) -> Div {
        let offers = self.offers(cx);
        let count = |groups: &[Group]| {
            offers
                .iter()
                .filter(|offer| groups.contains(&offer.group))
                .count()
        };
        let tabs = [
            format!("Servers  {}", count(&[Group::Installed])),
            format!("Formatters  {}", count(&[Group::Formatter])),
            format!("Linters  {}", count(&[Group::Linter])),
        ];
        let control = tabs
            .into_iter()
            .fold(SegmentedControl::new("servers-page"), |control, label| {
                control.option(label, None)
            })
            .selected(self.page)
            .on_select(cx.processor(|this, ix: usize, _, cx| {
                this.page = ix;
                cx.notify();
            }));
        let groups: &[(Group, &str, &str)] = match self.page {
            0 => &[
                (
                    Group::Installed,
                    "Installed",
                    "They start on their own when you open a file of their language.",
                ),
                (
                    Group::Suggested,
                    "Suggested",
                    "The usual one for each language.",
                ),
            ],
            1 => &[(
                Group::Formatter,
                "Formatters",
                "One for each language. Turning one on turns off the others for its languages.",
            )],
            _ => &[(
                Group::Linter,
                "Linters",
                "They check each file when you open or save it.",
            )],
        };
        let mut offers = offers;
        let mut cards: Vec<AnyElement> = Vec::new();
        for (group, title, about) in groups {
            let (mine, rest): (Vec<_>, Vec<_>) =
                offers.into_iter().partition(|offer| offer.group == *group);
            offers = rest;
            cards.extend(render_card(title, about, mine, cx));
        }
        let memory: Vec<_> = if self.page == 0 {
            self.memory_rows(cx)
                .into_iter()
                .map(|row| render_row(row, cx))
                .collect()
        } else {
            Vec::new()
        };
        v_flex()
            .w_full()
            .gap_6()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(h_flex().child(control))
                    .child(div().flex_1())
                    .child(
                        Button::new("server-store", "Find more")
                            .icon(IconName::Search)
                            .size(ButtonSize::Compact)
                            .tooltip("Hundreds of servers from the Mason registry")
                            .on_click(|_, window, cx| {
                                act(window, cx, |workspace, window, cx| {
                                    workspace.open_store(window, cx)
                                })
                            }),
                    ),
            )
            .children(cards)
            .when(!memory.is_empty(), |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .child(Label::new("Memory").semibold())
                        .children(memory),
                )
            })
    }

    fn add_tool(&mut self, tool: &'static Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = Some(tool.name);
        let work = crate::git::query(cx, move || crate::language::store::install_named(tool.name));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |this, window, cx| {
                this.adding = None;
                let failed = outcome.is_err();
                let text = outcome.map_or_else(
                    |error| format!("{} was not installed: {error}", tool.title),
                    |_| format!("{} installed", tool.title),
                );
                act(window, cx, move |workspace, _, cx| {
                    workspace.toast(text, failed, cx)
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn matches(&self, section: Section, query: &str, cx: &mut Context<Self>) -> Vec<Row> {
        let about = section.words();
        let mut rows: Vec<_> = self
            .rows(section, cx)
            .into_iter()
            .filter_map(|row| {
                let label = row.label.to_lowercase();
                let text = format!(
                    "{label} {} {} {about}",
                    row.detail.to_lowercase(),
                    row.keys.join(" ").replace('_', " ")
                );
                query
                    .split_whitespace()
                    .all(|word| finds(&text, word))
                    .then(|| {
                        (
                            !label.contains(query),
                            !query.split_whitespace().all(|word| finds(&label, word)),
                            row,
                        )
                    })
            })
            .collect();
        rows.sort_by_key(|(first, second, _)| (*first, *second));
        rows.into_iter().map(|(.., row)| row).collect()
    }

    fn visible_shortcuts(&self, query: &str) -> Vec<usize> {
        let about = Section::Keyboard.words();
        let found = (0..self.shortcuts.len()).filter(|ix| {
            let shortcut = &self.shortcuts[*ix];
            let text = format!("{} {} {about}", shortcut.title, shortcut.keys).to_lowercase();
            query.split_whitespace().all(|word| finds(&text, word))
        });
        found.collect()
    }

    fn render_bases(&self, cx: &mut Context<Self>) -> Div {
        let base = settings::text("keymap_base", cx);
        let control = keymaps::BASES.iter().fold(
            SegmentedControl::new("keymap-base").size(ButtonSize::Compact),
            |control, (name, _)| control.option(*name, None),
        );
        h_flex()
            .w_full()
            .gap_3()
            .child(
                Label::new("Based on")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                h_flex().child(
                    control
                        .selected(
                            keymaps::BASES
                                .iter()
                                .position(|(name, _)| *name == base)
                                .unwrap_or(0),
                        )
                        .on_select(cx.processor(|this, ix: usize, _, cx| {
                            keymap::set_base(keymaps::BASES[ix].0, cx);
                            this.shortcuts = shortcuts(cx);
                            cx.notify();
                        })),
                ),
            )
            .child(div().flex_1())
            .child(
                Button::new("keymap-import", "Import…")
                    .icon(IconName::Upload)
                    .size(ButtonSize::Compact)
                    .tooltip("keybindings.json of VS Code, keymap.json of Zed or a JetBrains .xml")
                    .on_click(cx.listener(|this, _, window, cx| this.import_keys(window, cx))),
            )
    }

    fn import_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let text = match paths.first().and_then(|path| keymaps::read_file(path)) {
                    Some((source, found)) => {
                        let base = match source {
                            keymaps::Source::Code => "VS Code",
                            keymaps::Source::Zed => "Zed",
                            keymaps::Source::JetBrains => "JetBrains",
                        };
                        let count = keymap::import(base, &found, cx);
                        this.shortcuts = shortcuts(cx);
                        let missing = if found.unknown.is_empty() { String::new() } else { format!(", {} are for things EditAR does not have", found.unknown.len()) };
                        (format!("{base} shortcuts in use, with {count} of your changes{missing}"), false)
                    }
                    None => ("That file has no shortcuts. Use keybindings.json, keymap.json or a JetBrains .xml.".into(), true),
                };
                act(window, cx, move |workspace, _, cx| workspace.toast(text.0, text.1, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_recording(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let interceptor = cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            let key = event.keystroke.clone();
            weak.update(cx, |this, cx| this.record(key, cx)).ok();
        });
        self.recording = Some((ix, interceptor));
        window.focus(&self.focus);
        cx.notify();
    }

    fn record(&mut self, key: gpui::Keystroke, cx: &mut Context<Self>) {
        if ["shift", "control", "alt", "platform", "function"].contains(&key.key.as_str()) {
            return;
        }
        if self.recording.is_none() {
            return;
        }
        if key.key == "escape" && !key.modifiers.modified() {
            self.recording = None;
            self.strokes.clear();
            self.pause = None;
            return cx.notify();
        }
        self.strokes.push(key.unparse());
        let full = self.strokes.len() == 2;
        self.pause = Some(cx.spawn(async move |this, cx| {
            if !full {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(900))
                    .await;
            }
            this.update(cx, |this, cx| this.keep(cx)).ok();
        }));
        cx.notify();
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let strokes = std::mem::take(&mut self.strokes).join(" ");
        if let Some((ix, _)) = self.recording.take() {
            let shortcut = &self.shortcuts[ix];
            keymap::rebind(
                shortcut.name,
                &shortcut.context,
                &shortcut.raw,
                Some(&strokes),
                cx,
            );
            self.shortcuts = shortcuts(cx);
        }
        cx.notify();
    }

    fn render_shortcut(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let shortcut = &self.shortcuts[ix];
        let keys = if self
            .recording
            .as_ref()
            .is_some_and(|(recording, _)| *recording == ix)
        {
            div()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(colors.accent)
                .child(
                    Label::new(if self.strokes.is_empty() {
                        "Press keys… Esc cancels".to_string()
                    } else {
                        format!("{} …", self.strokes.join(" "))
                    })
                    .size(LabelSize::XSmall)
                    .color(Color::Accent),
                )
                .into_any_element()
        } else {
            h_flex()
                .id(("shortcut-keys", ix))
                .gap_2()
                .cursor_pointer()
                .tooltip(Tooltip::text("Click to change"))
                .when(!shortcut.raw.is_empty(), |this| {
                    this.child(Kbd::new(shortcut.keys.clone()))
                })
                .when(shortcut.raw.is_empty(), |this| {
                    this.child(
                        Label::new("Add")
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                })
                .when_some(shortcut.clash.clone(), |this, other| {
                    this.child(
                        div()
                            .id(("shortcut-clash", ix))
                            .child(
                                Icon::new(IconName::AlertTriangle)
                                    .size(IconSize::XSmall)
                                    .color(Color::Warning),
                            )
                            .tooltip(Tooltip::text(format!(
                                "“{other}” uses the same keys. The last one assigned wins."
                            ))),
                    )
                })
                .when(shortcut.custom, |this| {
                    this.child(
                        Label::new("Custom")
                            .size(LabelSize::XSmall)
                            .color(Color::Accent),
                    )
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.start_recording(ix, window, cx)),
                )
                .into_any_element()
        };
        let weak = cx.entity().downgrade();
        let custom = shortcut.custom;
        h_flex()
            .id(("shortcut", ix))
            .w_full()
            .h(ui::fit(38., 28.))
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(colors.border_variant)
            .hover(|style| style.bg(colors.grid_row_hover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(shortcut.title.clone()).truncate()),
            )
            .child(
                div().w(px(160.)).child(
                    Label::new(shortcut.context.clone().unwrap_or_default())
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate(),
                ),
            )
            .child(div().w(px(190.)).child(keys))
            .context_menu(move |menu, _, _| {
                let another = weak.clone();
                let change = |reset: bool| {
                    let weak = weak.clone();
                    move |_: &mut Window, cx: &mut App| {
                        weak.update(cx, |this, cx| {
                            let shortcut = &this.shortcuts[ix];
                            if reset {
                                keymap::reset(shortcut.name, &shortcut.context, &shortcut.raw, cx);
                            } else {
                                keymap::rebind(
                                    shortcut.name,
                                    &shortcut.context,
                                    &shortcut.raw,
                                    None,
                                    cx,
                                );
                            }
                            this.shortcuts = shortcuts(cx);
                            cx.notify();
                        })
                        .ok();
                    }
                };
                menu.item(
                    ContextMenuItem::new("Add another shortcut")
                        .icon(IconName::Plus)
                        .on_click(move |window, cx| {
                            another
                                .update(cx, |this, cx| {
                                    let from = &this.shortcuts[ix];
                                    let fresh = Shortcut {
                                        title: from.title.clone(),
                                        name: from.name,
                                        context: from.context.clone(),
                                        raw: String::new(),
                                        keys: "".into(),
                                        custom: false,
                                        clash: None,
                                    };
                                    this.shortcuts.insert(ix + 1, fresh);
                                    this.start_recording(ix + 1, window, cx);
                                })
                                .ok();
                        }),
                )
                .item(
                    ContextMenuItem::new("Reset to default")
                        .icon(IconName::RotateCcw)
                        .disabled(!custom)
                        .on_click(change(true)),
                )
                .item(
                    ContextMenuItem::new("Remove shortcut")
                        .icon(IconName::Trash)
                        .on_click(change(false)),
                )
            })
            .into_any_element()
    }

    fn render_header(&self, section: Section, compact: bool, cx: &mut Context<Self>) -> Div {
        let (title, icon, detail) = section.describe();
        let reset = match section {
            Section::Keyboard => self.shortcuts.iter().any(|shortcut| shortcut.custom),
            Section::Commands
            | Section::Services
            | Section::Servers
            | Section::About
            | Section::Agent => false,
            _ => !compact,
        };
        h_flex()
            .gap_4()
            .pb_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(icon).color(Color::Accent))
                            .child(
                                Label::new(title)
                                    .size(if compact {
                                        LabelSize::Large
                                    } else {
                                        LabelSize::Title
                                    })
                                    .semibold(),
                            ),
                    )
                    .when(!compact, |this| {
                        this.child(
                            Label::new(detail)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                    }),
            )
            .when(reset, |this| {
                this.child(
                    Button::new("settings-reset", "Reset to defaults")
                        .icon(IconName::RotateCcw)
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Outlined)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if section == Section::Keyboard {
                                keymap::reset_all(cx);
                                this.shortcuts = shortcuts(cx);
                                return;
                            }
                            if section == Section::Layout {
                                act(window, cx, |workspace, window, cx| {
                                    workspace.reset_layout(window, cx)
                                });
                            }
                            for key in this.rows(section, cx).into_iter().flat_map(|row| row.keys) {
                                settings::set(key, settings::default(key), cx);
                            }
                        })),
                )
            })
    }

    fn render_nav(&self, query: &str, window: &Window, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let items = Section::ALL.into_iter().enumerate().map(|(ix, section)| {
            let (label, icon, _) = section.describe();
            let count = (!query.is_empty()).then(|| match section {
                Section::Keyboard => self.visible_shortcuts(query).len(),
                _ => self.matches(section, query, cx).len(),
            });
            let color = if count == Some(0) {
                Color::Disabled
            } else {
                Color::Default
            };
            ListItem::new(("settings-nav", ix))
                .selected(count.is_none() && section == self.section)
                .start_slot(Icon::new(icon).color(if count == Some(0) {
                    Color::Disabled
                } else {
                    Color::Muted
                }))
                .child(Label::new(label).color(color))
                .when_some(count.filter(|count| *count > 0), |this, count| {
                    this.end_slot(CountBadge::new(count).color(Color::Muted))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show(section, cx);
                    window.focus(&this.focus);
                }))
        });
        let items: Vec<_> = items.collect();
        v_flex()
            .w(px(240.))
            .flex_none()
            .h_full()
            .bg(colors.surface)
            .border_r_1()
            .border_color(colors.border_variant)
            .child(
                div()
                    .w_full()
                    .p_3()
                    .child(
                        h_flex()
                            .pb_3()
                            .gap_2()
                            .child(Icon::new(IconName::Settings).color(Color::Muted))
                            .child(Label::new("Settings").size(LabelSize::Large).semibold()),
                    )
                    .child(
                        div()
                            .w(px(240.) - rems_from_px(24.).to_pixels(window.rem_size()) - px(1.))
                            .child(self.search.clone()),
                    ),
            )
            .child(
                div()
                    .id("settings-sections")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().px_1p5().pb_2().gap_0p5().children(items)),
            )
    }

    fn scrolled(&self, content: Div) -> AnyElement {
        div()
            .id("settings-content")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .px(ui::fit(32., 20.))
                    .pt(ui::fit(24., 14.))
                    .pb(ui::fit(48., 24.))
                    .child(content.w(px(820.)).flex_shrink().min_w_0()),
            )
            .into_any_element()
            .with_scroll("settings-bar", self.scroll.clone())
            .into_any_element()
    }
}

fn render_card(
    title: &'static str,
    about: &'static str,
    mine: Vec<Offer>,
    cx: &App,
) -> Option<AnyElement> {
    let colors = cx.theme().colors;
    if mine.is_empty() {
        return None;
    }
    let last = mine.len() - 1;
    let lines = mine.into_iter().enumerate().map(|(ix, offer)| {
        let failed = offer.failure.is_some();
        h_flex()
            .w_full()
            .px_4()
            .py(ui::fit(10., 5.))
            .gap_3()
            .when(ix != last, |this| {
                this.border_b_1().border_color(colors.border_variant)
            })
            .child(
                div()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(offer.state.1.hsla(cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(offer.name).medium().truncate())
                    .child(
                        Label::new(offer.failure.unwrap_or(offer.detail))
                            .size(LabelSize::Small)
                            .color(if failed { Color::Danger } else { Color::Muted })
                            .truncate(),
                    ),
            )
            .child(
                Label::new(offer.state.0)
                    .size(LabelSize::Small)
                    .color(offer.state.1),
            )
            .child(
                h_flex()
                    .flex_none()
                    .min_w(rems_from_px(112.))
                    .justify_end()
                    .child(offer.control),
            )
    });
    Some(
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new(title).semibold())
                    .child(Label::new(about).size(LabelSize::Small).color(Color::Muted)),
            )
            .child(
                v_flex()
                    .w_full()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.surface.opacity(0.5))
                    .children(lines),
            )
            .into_any_element(),
    )
}

fn render_row(row: Row, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    let key = row.keys[0];
    let reset = (!["agents", "mcp", "servers", "custom_commands"].contains(&key)
        && !settings::is_default(key, cx))
    .then(|| {
        IconButton::new(
            SharedString::from(format!("reset-{key}")),
            IconName::RotateCcw,
        )
        .size(ButtonSize::Compact)
        .tooltip("Reset to default")
        .on_click(move |_, _, cx| settings::set(key, settings::default(key), cx))
    });
    let header = v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            h_flex()
                .gap_1()
                .h(rems_from_px(20.))
                .child(Label::new(row.label).medium())
                .children(reset),
        )
        .when(!row.detail.is_empty(), |this| {
            this.child(
                div()
                    .text_size(LabelSize::Small.px())
                    .line_height(rems_from_px(16.))
                    .text_color(colors.text_muted)
                    .child(row.detail),
            )
        });
    if row.stacked {
        v_flex()
            .gap_3()
            .child(header)
            .child(div().w_full().min_w_0().child(row.control))
    } else {
        h_flex().gap_6().child(header).child(
            h_flex()
                .flex_none()
                .max_w(gpui::relative(0.6))
                .justify_end()
                .child(row.control),
        )
    }
    .w_full()
    .py(ui::fit(12., 7.))
    .border_b_1()
    .border_color(colors.border_variant)
    .into_any_element()
}

fn package_managers(cx: &App) -> AnyElement {
    let current = settings::text("package_manager", cx);
    let have = crate::language::packages::installed();
    let options = std::iter::once("Automatic").chain(
        crate::language::packages::TOOLS
            .into_iter()
            .filter(|tool| have.contains(tool) || *tool == current),
    );
    Select::new("package_manager", current.clone())
        .size(ButtonSize::Compact)
        .options(options.map(|name| {
            SelectOption::new(name)
                .selected(name == current)
                .on_select(move |_, cx| settings::set("package_manager", json!(name), cx))
        }))
        .into_any_element()
}

pub fn vim_sources(cx: &App) -> AnyElement {
    let count = settings::get("vim_keys", cx).as_array().map_or(0, Vec::len);
    let found = cx.global::<crate::vim::view::Vims>().sources.clone();
    h_flex()
        .flex_wrap()
        .gap_2()
        .children(found.iter().cloned().enumerate().map(|(ix, found)| {
            let own = settings::get("vim_keys", cx);
            let used = settings::flag("vim", cx)
                && found
                    .options
                    .iter()
                    .all(|(key, value)| settings::get(key, cx) == *value)
                && found
                    .keys
                    .iter()
                    .all(|key| own.as_array().is_some_and(|own| own.contains(key)));
            let label = if used {
                format!("Using {}", found.name)
            } else if found.keys.is_empty() {
                format!("Use {}", found.name)
            } else {
                format!("Use {} ({} keys)", found.name, found.keys.len())
            };
            Button::new(("vim-source", ix), label)
                .icon(if used {
                    IconName::Check
                } else {
                    IconName::Download
                })
                .selected(used)
                .size(ButtonSize::Compact)
                .when(found.unknown > 0, |this| {
                    this.tooltip(format!(
                        "{} of its keys run things EditAR does not have",
                        found.unknown
                    ))
                })
                .on_click(move |_, _, cx| crate::vim::import::apply(&found, cx))
        }))
        .when(count > 0, |this| {
            this.child(
                Label::new(format!("{count} of your own"))
                    .size(LabelSize::Small)
                    .color(Color::Success),
            )
        })
        .when(count == 0 && found.is_empty(), |this| {
            this.child(
                Label::new("None found")
                    .size(LabelSize::Small)
                    .color(Color::Placeholder),
            )
        })
        .into_any_element()
}

fn segmented<const N: usize>(
    key: &'static str,
    options: [(&'static str, Value); N],
    cx: &App,
) -> AnyElement {
    let current = settings::get(key, cx);
    let selected = options
        .iter()
        .position(|(_, value)| *value == current)
        .unwrap_or(usize::MAX);
    options
        .iter()
        .fold(
            SegmentedControl::new(key).size(ButtonSize::Compact),
            |control, (label, _)| control.option(*label, None),
        )
        .selected(selected)
        .on_select(move |ix, _, cx| settings::set(key, options[ix].1.clone(), cx))
        .into_any_element()
}

fn same<const N: usize>(options: [&'static str; N]) -> [(&'static str, Value); N] {
    options.map(|option| (option, json!(option)))
}

fn number(key: &'static str, mut options: Vec<u64>, unit: &'static str, cx: &App) -> AnyElement {
    let round = |value: Value| value.as_f64().unwrap_or(0.).round() as u64;
    let (current, standard) = (round(settings::get(key, cx)), round(settings::default(key)));
    options.extend([current, standard]);
    options.sort();
    options.dedup();
    Select::new(key, format!("{current}{unit}"))
        .size(ButtonSize::Compact)
        .options(options.into_iter().map(|value| {
            let option = SelectOption::new(format!("{value}{unit}")).selected(value == current);
            let option = if value == standard {
                option.detail("Default")
            } else {
                option
            };
            option.on_select(move |_, cx| settings::set(key, json!(value), cx))
        }))
        .into_any_element()
}

fn font_size(key: &'static str, cx: &App) -> AnyElement {
    let current = settings::font_size(key, cx).round() as u64;
    let standard = if settings::text("density", cx) == "Compact" {
        13
    } else {
        14
    };
    Select::new(key, format!("{current} px"))
        .icon(IconName::Type)
        .size(ButtonSize::Compact)
        .options((10..=22).map(|size| {
            let option = SelectOption::new(format!("{size} px")).selected(size == current);
            let option = if size == standard {
                option.detail("Default")
            } else {
                option
            };
            option.on_select(move |_, cx| {
                settings::set(
                    key,
                    if size == standard {
                        Value::Null
                    } else {
                        json!(size)
                    },
                    cx,
                )
            })
        }))
        .into_any_element()
}

fn theme_cards(root: Option<std::sync::Arc<std::path::Path>>, cx: &App) -> Div {
    let more = h_flex()
        .gap_2()
        .child(
            Button::new("themes-more", "More themes")
                .icon(IconName::Palette)
                .size(ButtonSize::Compact)
                .on_click(|_, window, cx| {
                    act(window, cx, |workspace, window, cx| {
                        workspace.open_themes(true, window, cx)
                    })
                }),
        )
        .child(
            Button::new("themes-own", "Create or import")
                .icon(IconName::Plus)
                .size(ButtonSize::Compact)
                .on_click(|_, window, cx| {
                    act(window, cx, |workspace, window, cx| {
                        workspace.open_themes(false, window, cx)
                    })
                }),
        );
    v_flex()
        .gap_3()
        .child(theme_list(cx))
        .children(root.map(|root| crate::settings::themes::only_here(&root, cx)))
        .child(more)
}

pub fn theme_list(cx: &App) -> Div {
    let colors = cx.theme().colors;
    let current = cx.theme().name.clone();
    h_flex()
        .flex_wrap()
        .gap_3()
        .children(theme::themes(cx).into_iter().enumerate().map(|(ix, meta)| {
            let selected = meta.name == current;
            let name = meta.name.clone();
            v_flex()
                .id(("theme-card", ix))
                .p_1()
                .gap_2()
                .rounded_lg()
                .border_2()
                .border_color(if selected {
                    colors.accent
                } else {
                    transparent_black()
                })
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .child(preview(meta.preview))
                .child(
                    h_flex()
                        .px_1()
                        .pb_1()
                        .justify_between()
                        .child(
                            v_flex().child(Label::new(meta.name).medium()).child(
                                Label::new(if meta.appearance == Appearance::Dark {
                                    "Dark"
                                } else {
                                    "Light"
                                })
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                            ),
                        )
                        .when(selected, |this| {
                            this.child(
                                Icon::new(IconName::CheckCircle)
                                    .size(IconSize::Small)
                                    .color(Color::Accent),
                            )
                        }),
                )
                .on_click(move |_, _, cx| settings::set("theme", json!(name.as_ref()), cx))
        }))
}

fn preview(p: ThemePreview) -> Div {
    let line = |color: Hsla, width: f32| {
        div()
            .h(rems_from_px(4.))
            .w(rems_from_px(width))
            .rounded_full()
            .bg(color)
    };
    let pair = |a: (Hsla, f32), b: (Hsla, f32)| {
        h_flex().gap_1().child(line(a.0, a.1)).child(line(b.0, b.1))
    };
    v_flex()
        .w(rems_from_px(188.))
        .h(ui::fit(112., 84.))
        .rounded_md()
        .overflow_hidden()
        .bg(p.background)
        .border_1()
        .border_color(p.border)
        .child(div().h(rems_from_px(3.)).w_full().bg(p.accent))
        .child(
            h_flex()
                .flex_1()
                .items_start()
                .child(
                    v_flex()
                        .w(rems_from_px(52.))
                        .h_full()
                        .p_1p5()
                        .gap_1p5()
                        .bg(p.surface)
                        .border_r_1()
                        .border_color(p.border)
                        .child(line(p.text_muted, 30.))
                        .child(line(p.accent, 24.))
                        .child(line(p.text_muted, 34.))
                        .child(line(p.text_muted, 20.)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .h_full()
                        .p_2()
                        .gap_1p5()
                        .child(pair((p.accent, 22.), (p.text, 46.)))
                        .child(pair((p.text_muted, 30.), (p.text, 26.)))
                        .child(pair((p.accent, 14.), (p.text_muted, 52.)))
                        .child(line(p.text, 36.)),
                ),
        )
}

pub fn swatches(cx: &App) -> Div {
    let colors = cx.theme().colors;
    let current = theme::active_accent(cx);
    h_flex()
        .gap_4()
        .children(Accent::ALL.into_iter().enumerate().map(|(ix, accent)| {
            let selected = accent == current;
            v_flex()
                .id(("accent", ix))
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .child(
                    h_flex()
                        .size(rems_from_px(30.))
                        .justify_center()
                        .rounded_full()
                        .bg(accent.swatch(cx.theme().appearance))
                        .border_2()
                        .border_color(if selected {
                            colors.text
                        } else {
                            transparent_black()
                        })
                        .when(selected, |this| {
                            this.child(Icon::new(IconName::Check).color(Color::OnAccent))
                        }),
                )
                .child(
                    Label::new(accent.label())
                        .size(LabelSize::XSmall)
                        .color(if selected {
                            Color::Default
                        } else {
                            Color::Muted
                        }),
                )
                .on_click(move |_, _, cx| settings::set("accent", json!(accent.label()), cx))
        }))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let query = self.query(cx);
        let nav = self.render_nav(&query, window, cx);
        let content = if !query.is_empty() {
            let mut blocks = Vec::new();
            let mut order = Section::ALL;
            order.sort_by_key(|section| {
                !query
                    .split_whitespace()
                    .all(|word| finds(&section.describe().0.to_lowercase(), word))
            });
            for section in order {
                let body: Vec<_> = match section {
                    Section::Keyboard => self
                        .visible_shortcuts(&query)
                        .into_iter()
                        .take(40)
                        .map(|ix| self.render_shortcut(ix, cx))
                        .collect(),
                    _ => self
                        .matches(section, &query, cx)
                        .into_iter()
                        .map(|row| render_row(row, cx))
                        .collect(),
                };
                if !body.is_empty() {
                    blocks.push(
                        v_flex()
                            .gap_1()
                            .child(self.render_header(section, true, cx))
                            .children(body),
                    );
                }
            }
            if blocks.is_empty() {
                EmptyState::new(
                    IconName::Search,
                    "No matching settings",
                    format!("Nothing matches “{query}”."),
                )
                .into_any_element()
            } else {
                self.scrolled(v_flex().gap_8().children(blocks))
            }
        } else if self.section == Section::Keyboard {
            let head = |text: &'static str| {
                Label::new(text)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .medium()
            };
            v_flex()
                .size_full()
                .px(ui::fit(32., 20.))
                .pt(ui::fit(24., 14.))
                .pb_4()
                .gap_3()
                .child(self.render_header(Section::Keyboard, false, cx))
                .child(self.render_bases(cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .rounded_md()
                        .border_1()
                        .border_color(colors.border_variant)
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .flex_none()
                                .h(rems_from_px(30.))
                                .px_3()
                                .gap_3()
                                .bg(colors.grid_header)
                                .border_b_1()
                                .border_color(colors.border_variant)
                                .child(div().flex_1().child(head("Action")))
                                .child(div().w(px(160.)).child(head("Where")))
                                .child(div().w(px(190.)).child(head("Keystroke"))),
                        )
                        .child(
                            uniform_list(
                                "settings-shortcuts",
                                self.shortcuts.len(),
                                cx.processor(|this, range: Range<usize>, _, cx| {
                                    range
                                        .map(|ix| this.render_shortcut(ix, cx))
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .flex_1(),
                        ),
                )
                .into_any_element()
        } else if let Some(options) = self
            .options
            .clone()
            .filter(|_| self.section == Section::Servers)
        {
            let back = Button::new("options-back", "Language servers")
                .icon(IconName::ArrowLeft)
                .style(ButtonStyle::Ghost)
                .size(ButtonSize::Compact)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.options = None;
                    cx.notify();
                }));
            self.scrolled(
                v_flex()
                    .gap_3()
                    .child(h_flex().child(back))
                    .child(div().w_full().min_w_0().child(options)),
            )
        } else if self.section == Section::Servers {
            let body = self.render_servers(cx);
            self.scrolled(
                v_flex()
                    .gap_4()
                    .child(self.render_header(Section::Servers, false, cx))
                    .child(div().w_full().min_w_0().child(self.languages.clone()))
                    .child(body),
            )
        } else if self.section == Section::Agent {
            let body = self.render_agent(cx);
            self.scrolled(
                v_flex()
                    .gap_4()
                    .child(self.render_header(Section::Agent, false, cx))
                    .child(body),
            )
        } else if self.section == Section::Services {
            self.scrolled(
                v_flex()
                    .gap_4()
                    .child(self.render_header(Section::Services, false, cx))
                    .child(div().w_full().min_w_0().child(self.services.clone())),
            )
        } else if self.section == Section::Commands {
            self.scrolled(
                v_flex()
                    .gap_4()
                    .child(self.render_header(Section::Commands, false, cx))
                    .child(div().w_full().min_w_0().child(self.commands.clone())),
            )
        } else {
            let rows: Vec<_> = self
                .rows(self.section, cx)
                .into_iter()
                .map(|row| render_row(row, cx))
                .collect();
            self.scrolled(
                v_flex()
                    .gap_2()
                    .child(self.render_header(self.section, false, cx))
                    .child(v_flex().children(rows)),
            )
        };
        h_flex()
            .key_context(
                if self.recording.is_some() || self.commands.read(cx).is_recording() {
                    "Settings KeyRecorder"
                } else {
                    "Settings"
                },
            )
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.search.read(cx).focus(window)
            }))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.search.update(cx, |search, cx| search.clear(cx))
            }))
            .size_full()
            .bg(colors.editor)
            .child(nav)
            .child(div().flex_1().min_w_0().h_full().child(content))
    }
}
