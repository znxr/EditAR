pub mod buffer;
pub mod color_picker;
pub mod editorconfig;
pub mod excerpts;
pub mod folds;
pub mod ghost;
pub mod lens;
pub mod peek;
pub mod shape;
pub mod syntax;
mod tags;
pub mod view;

use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    Bounds, ClipboardItem, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    Subscription, Task, UTF16Selection, point,
};
use regex::{Regex, RegexBuilder};
use ropey::Rope;
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    debug::{Break, Debugger},
    editor::buffer::{Buffer, Selection, is_word},
    editor::syntax::{Kind, Lang, Syntax},
    editor::view::Layout,
    fuzzy,
    git::conflicts::{self, Conflict},
    git::{self, Blame, Git, GitEvent, Hunk},
    language::lsp::{self, Diagnostic, Lsp, LspEvent},
    language::tools,
    settings,
    settings::schema,
    tests::{Proof, Tests},
    viewer::markdown::{self, Segment},
    viewer::preview::MarkdownView,
};

gpui::actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveWordLeft,
        MoveWordRight,
        MoveHome,
        MoveEnd,
        MoveStart,
        MoveFinish,
        PageUp,
        PageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectStart,
        SelectFinish,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        SelectLine,
        SelectNext,
        SelectAllMatches,
        CursorAbove,
        CursorBelow,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteLine,
        Newline,
        NewlineBelow,
        NewlineAbove,
        Indent,
        Outdent,
        SuggestCode,
        MoveLineUp,
        MoveLineDown,
        DuplicateUp,
        DuplicateDown,
        ToggleComment,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        Escape,
        Find,
        Replace,
        FindNext,
        FindPrevious,
        Complete,
        Hover,
        SignatureHelp,
        GoToDefinition,
        PeekDefinition,
        PeekReferences,
        FindReferences,
        Rename,
        CodeActions,
        Format,
        GoToBracket,
        NextChange,
        PreviousChange,
        RevertChange,
        StageChange,
        NextProblem,
        PreviousProblem,
        Fold,
        Unfold,
        ToggleFold,
        FoldAll,
        UnfoldAll,
        FoldRecursively,
        UnfoldRecursively,
        FoldLevel1,
        FoldLevel2,
        FoldLevel3,
        FoldLevel4,
        FoldLevel5,
        FoldLevel6,
        FoldLevel7,
        ExpandSelection,
        ShrinkSelection,
        JoinLines,
        ToggleCase,
        UpperCase,
        LowerCase,
        FormatWith,
        FormatSelection,
        CursorsAtLineEnds,
        ScrollLineUp,
        ScrollLineDown,
        DeleteToLineEnd,
        GoToImplementation,
        ShowCallers,
        ShowCalls,
        GoToTypeDefinition
    ]
);

const SYNC_PARSE_LIMIT: usize = 100_000;
const HIGHLIGHT_MARGIN: usize = 3_000;
const HIGHLIGHT_LIMIT: usize = 8_000_000;
const LSP_LIMIT: usize = 4_000_000;
const FIND_LIMIT: usize = 20_000;
const LEAVE_DELAY: Duration = Duration::from_millis(350);
pub const BLINK: Duration = Duration::from_millis(530);

#[derive(Default, PartialEq)]
pub struct Marks {
    pub breaks: Vec<Break>,
    pub at: Option<(usize, bool)>,
    pub active: bool,
    pub beside: Vec<(usize, SharedString)>,
}

pub enum EditorEvent {
    Mirrored,
    Jumped((usize, usize)),
    Order(crate::vim::ex::Order),
    Formatters,
    Fix(Value, crate::language::rpc::Rpc),
    AskAgent(String, bool),
    Changed,
    Saved,
    Open(PathBuf, Option<Value>),
    Locations {
        title: String,
        word: String,
        found: Vec<Value>,
        defined: Vec<Value>,
    },
    Actions(Vec<(String, Value, lsp::Provider)>),
    Peek {
        title: String,
        at: usize,
        found: Vec<Value>,
    },
    Unpeeked(Entity<Editor>),
    Rename(String),
    Edit(Value),
    Message(String),
}

#[derive(Clone, Copy)]
pub enum Motion {
    Left,
    Right,
    Up(usize),
    Down(usize),
    WordLeft,
    WordRight,
    Home,
    End,
    Start,
    Finish,
}

pub struct Completion {
    pub items: Vec<(usize, Vec<usize>)>,
    pub all: Vec<(Value, Option<lsp::Provider>)>,
    pub selected: usize,
    pub start: usize,
    pub scroll: gpui::UniformListScrollHandle,
}

pub struct Popup {
    pub at: usize,
    pub segments: Vec<Segment>,
    pub signature: bool,
    pub problem: Option<(String, usize)>,
    pub fixes: Vec<(SharedString, Value, crate::language::rpc::Rpc)>,
    pub bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
}

pub struct FindBar {
    pub query: Entity<TextInput>,
    pub replacement: Entity<TextInput>,
    pub replacing: bool,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub matches: Vec<Range<usize>>,
    pub invalid: bool,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone)]
pub enum Drag {
    Map,
    Text(Range<usize>, usize),
    Scrollbar(f32),
    Across(f32),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Reveal {
    Nearest,
    Center,
}

pub struct Alternate {
    pub name: &'static str,
    pub view: gpui::AnyView,
    pub focus: FocusHandle,
}

pub struct Minimap {
    pub version: usize,
    pub range: Range<usize>,
    pub look: theme::SyntaxColors,
    pub image: Arc<gpui::RenderImage>,
}

pub struct Editor {
    pub effects: (bool, bool),
    pub map: Option<Minimap>,
    pub map_task: Option<Task<()>>,
    pub path: Option<PathBuf>,
    pub title: SharedString,
    pub buffer: Buffer,
    pub focus: FocusHandle,
    pub scroll: gpui::Point<Pixels>,
    pub glide: Option<(gpui::Point<Pixels>, Instant)>,
    pub layout: Option<Rc<Layout>>,
    pub reveal: Option<Reveal>,
    pub drag: Option<Drag>,
    pub hunks: Vec<Hunk>,
    pub conflicts: Vec<Conflict>,
    pub completion: Option<Completion>,
    pub ghost: Option<ghost::Ghost>,
    ghost_version: usize,
    ghost_task: Option<Task<()>>,
    pub popup: Option<Popup>,
    pub find: Option<FindBar>,
    pub vim: Option<crate::vim::Vim>,
    pub vim_line: Option<crate::vim::view::Line>,
    pub vim_note: Option<(SharedString, bool)>,
    pub found: Vec<Range<usize>>,
    pub blink_on: bool,
    pub hovering: Option<usize>,
    pub over_gutter: bool,
    pub over_pins: bool,
    pub blamed: Option<(Bounds<Pixels>, SharedString)>,
    lens_spots: Vec<(Bounds<Pixels>, usize)>,
    lenses: Vec<lens::Lens>,
    lensed: Option<(usize, Range<usize>)>,
    lensing: Option<Task<()>>,
    emptied: Option<(usize, usize, usize)>,
    pub enriched: Option<(usize, Range<usize>)>,
    pub enriching: Option<Task<()>>,
    pub highlights: Option<(usize, Range<usize>, Arc<Vec<Kind>>)>,
    pub diagnostics: Vec<(Range<usize>, Diagnostic)>,
    pub marked: Option<Range<usize>>,
    pub disk: Option<Arc<str>>,
    pub form: Option<Alternate>,
    pub show_form: bool,
    pub readonly: bool,
    pub results: Option<Vec<excerpts::Excerpt>>,
    coloring: Option<Task<()>>,
    pub peek: Option<peek::Peek>,
    pub suggests: bool,
    pub covered: bool,
    pub debugger: Option<Entity<Debugger>>,
    pub tests: Option<Entity<Tests>>,
    pub proof: Proof,
    pub debug: Marks,
    pub over_break: Option<usize>,
    pub lsp: Option<Entity<Lsp>>,
    pub git: Entity<Git>,
    base: Option<Arc<str>>,
    blame: Option<(usize, Vec<Arc<Blame>>)>,
    pub highlight_version: usize,
    grown: Vec<(Vec<Selection>, Vec<Selection>)>,
    goals: Vec<usize>,
    last_input: Instant,
    parsing: bool,
    hunk_task: Option<Task<()>>,
    blame_task: Option<Task<()>>,
    popup_task: Option<Task<()>>,
    pub saved_alone: bool,
    pub leaving: Option<(Pixels, Task<()>)>,
    completion_task: Option<Task<()>>,
    blink_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        match self.form.as_ref().filter(|_| self.show_form) {
            Some(form) => form.focus.clone(),
            None => self.focus.clone(),
        }
    }
}

impl Editor {
    pub fn preview(&self) -> Option<Entity<MarkdownView>> {
        let form = self.form.as_ref().filter(|_| self.show_form)?;
        form.view.clone().downcast().ok()
    }

    pub fn set_form(&mut self, on: bool, cx: &mut Context<Self>) {
        self.show_form = on && self.form.is_some();
        self.search(cx);
        self.completion = None;
        self.popup = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    pub fn new(
        path: Option<PathBuf>,
        text: &str,
        lsp: Option<Entity<Lsp>>,
        git: Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Self {
        let lang = Lang::for_path(path.as_deref().unwrap_or("".as_ref()));
        crate::vim::view::register(cx.weak_entity(), cx);
        let subscriptions = Self::listen(&lsp, &git, cx);
        let mut this = Self {
            effects: (false, false),
            map: None,
            map_task: None,
            title: path
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or("Untitled".into(), |name| {
                    name.to_string_lossy().into_owned().into()
                }),
            disk: path.is_some().then(|| text.into()),
            path,
            buffer: Buffer::new(text, lang),
            focus: cx.focus_handle().tab_stop(true),
            scroll: point(px(0.), px(0.)),
            glide: None,
            layout: None,
            reveal: None,
            drag: None,
            hunks: Vec::new(),
            ghost: None,
            ghost_version: 0,
            ghost_task: None,
            completion: None,
            popup: None,
            find: None,
            vim: None,
            vim_line: None,
            vim_note: None,
            found: Vec::new(),
            blink_on: true,
            hovering: None,
            debugger: None,
            tests: None,
            proof: Proof::default(),
            debug: Marks::default(),
            over_break: None,
            over_gutter: false,
            over_pins: false,
            blamed: None,
            lens_spots: Vec::new(),
            lenses: Vec::new(),
            lensed: None,
            lensing: None,
            emptied: None,
            enriched: None,
            enriching: None,
            highlights: None,
            conflicts: conflicts::find(text),
            diagnostics: Vec::new(),
            marked: None,
            form: None,
            show_form: false,
            readonly: false,
            results: None,
            coloring: None,
            peek: None,
            suggests: true,
            covered: false,
            lsp,
            git,
            base: None,
            blame: None,
            highlight_version: 0,
            grown: Vec::new(),
            goals: Vec::new(),
            last_input: Instant::now(),
            parsing: false,
            hunk_task: None,
            blame_task: None,
            popup_task: None,
            saved_alone: false,
            leaving: None,
            completion_task: None,
            blink_task: None,
            _subscriptions: subscriptions,
        };
        let style = this.style(cx);
        if let Some(crlf) = style.crlf.filter(|_| text.is_empty()) {
            this.buffer.crlf = crlf;
        }
        if let Some(indent) = style.indent {
            this.buffer.indent = indent;
        } else if crate::editor::buffer::detect_indent(text).is_none() {
            let wanted = settings::for_lang("indent", this.buffer.lang.id, cx);
            let wanted = wanted.as_str().unwrap_or_default();
            this.buffer.indent = match wanted
                .split(' ')
                .next()
                .and_then(|count| count.parse().ok())
            {
                Some(count @ 1..=16) => " ".repeat(count),
                _ if wanted == "Tabs" => "\t".into(),
                _ => "    ".into(),
            };
        }
        this.parse(cx);
        this.open_in_lsp(cx);
        this.load_base(cx);
        this.load_diagnostics(cx);
        this
    }

    fn style(&self, cx: &App) -> editorconfig::Style {
        self.path
            .as_ref()
            .filter(|_| settings::flag("editorconfig", cx))
            .map(|path| editorconfig::style(path))
            .unwrap_or_default()
    }

    fn listen(
        lsp: &Option<Entity<Lsp>>,
        git: &Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let mut subscriptions = vec![cx.subscribe(git, |this, _, event, cx| {
            if matches!(event, GitEvent::Changed) {
                this.load_base(cx);
            }
        })];
        if let Some(lsp) = lsp {
            subscriptions.push(cx.subscribe(lsp, |this, _, event, cx| match event {
                LspEvent::Diagnostics => this.load_diagnostics(cx),
                LspEvent::Refresh => this.refresh_extras(cx),
                _ => {}
            }));
        }
        subscriptions
    }

    pub fn follow(&mut self, lsp: Entity<Lsp>, git: Entity<Git>, cx: &mut Context<Self>) {
        if self.lsp.as_ref() == Some(&lsp) && self.git == git {
            return;
        }
        self.close_in_lsp(cx);
        (self.lsp, self.git) = (Some(lsp), git);
        self._subscriptions = Self::listen(&self.lsp, &self.git, cx);
        (self.base, self.blame) = (None, None);
        self.open_in_lsp(cx);
        self.load_diagnostics(cx);
        self.load_base(cx);
    }

    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.close_in_lsp(cx);
        self.title = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
            .into();
        self.buffer.lang = Lang::for_path(&path);
        self.path = Some(path);
        if let Some(indent) = self.style(cx).indent {
            self.buffer.indent = indent;
        }
        self.buffer.syntax = Syntax::default();
        self.parse(cx);
        self.open_in_lsp(cx);
        self.load_base(cx);
        cx.notify();
    }

    pub fn set_language(&mut self, lang: &'static Lang, cx: &mut Context<Self>) {
        self.close_in_lsp(cx);
        self.buffer.lang = lang;
        self.buffer.syntax = Syntax::default();
        self.parse(cx);
        self.open_in_lsp(cx);
        cx.notify();
    }

    fn open_in_lsp(&self, cx: &mut Context<Self>) {
        if let (Some(lsp), Some(path)) = (&self.lsp, &self.path)
            && self.buffer.len() < LSP_LIMIT
        {
            let (lang, rope) = (self.buffer.lang, self.buffer.rope.clone());
            lsp.update(cx, |lsp, cx| lsp.open(path.clone(), lang, rope, cx));
        }
    }

    pub fn close_in_lsp(&self, cx: &mut App) {
        if let (Some(lsp), Some(path)) = (&self.lsp, &self.path) {
            lsp.update(cx, |lsp, _| lsp.close(path));
        }
    }

    fn parse(&mut self, cx: &mut Context<Self>) {
        self.highlight_version += 1;
        if self.buffer.len() > HIGHLIGHT_LIMIT {
            return;
        }
        if self.buffer.len() < SYNC_PARSE_LIMIT {
            self.buffer.syntax = Syntax::parse(
                &self.buffer.rope,
                self.buffer.lang,
                Some(&self.buffer.syntax),
            );
            return;
        }
        if self.parsing {
            return;
        }
        self.parsing = true;
        let (rope, lang, old) = (
            self.buffer.rope.clone(),
            self.buffer.lang,
            self.buffer.syntax.clone(),
        );
        let version = self.highlight_version;
        let parsed = git::query(cx, move || Syntax::parse(&rope, lang, Some(&old)));
        cx.spawn(async move |this, cx| {
            let syntax = parsed.await;
            this.update(cx, |this, cx| {
                this.parsing = false;
                if this.highlight_version == version {
                    this.buffer.syntax = syntax;
                    this.highlight_version += 1;
                    cx.notify();
                } else {
                    this.parse(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn highlight(&mut self, range: Range<usize>) -> (usize, Arc<Vec<Kind>>) {
        if let Some((version, cached, kinds)) = &self.highlights
            && *version == self.highlight_version
            && cached.start <= range.start
            && range.end <= cached.end
        {
            return (cached.start, kinds.clone());
        }
        let start = self
            .buffer
            .clip(range.start.saturating_sub(HIGHLIGHT_MARGIN));
        let end = self
            .buffer
            .clip((range.end + HIGHLIGHT_MARGIN).min(self.buffer.len()));
        let kinds = Arc::new(self.decorate(start..end));
        self.highlights = Some((self.highlight_version, start..end, kinds.clone()));
        (start, kinds)
    }

    pub fn decorate(&self, range: Range<usize>) -> Vec<Kind> {
        let mut kinds = self
            .buffer
            .syntax
            .highlight(&self.buffer.rope, range.clone());
        let tokens = &self.buffer.tokens;
        let first = tokens.partition_point(|(token, _)| token.end <= range.start);
        for (token, kind) in tokens[first..]
            .iter()
            .take_while(|(token, _)| token.start < range.end)
        {
            let inside =
                token.start.max(range.start) - range.start..token.end.min(range.end) - range.start;
            for old in &mut kinds[inside] {
                if matches!(
                    old,
                    Kind::Plain | Kind::Function | Kind::Type | Kind::Constant | Kind::Operator
                ) {
                    *old = *kind;
                }
            }
        }
        if self.effects.0 {
            for (at, depth) in self.buffer.syntax.brackets(range.clone()) {
                if !matches!(kinds[at - range.start], Kind::String | Kind::Comment) {
                    kinds[at - range.start] = Kind::Bracket(depth);
                }
            }
        }
        if self.effects.1 {
            crate::editor::syntax::tag_comments(&self.buffer.slice(range).to_string(), &mut kinds);
        }
        kinds
    }

    fn load_base(&mut self, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let Some((root, path)) = git
            .root
            .clone()
            .zip(self.path.as_ref().and_then(|path| git.relative(path)))
        else {
            return;
        };
        let base = git::query(cx, move || {
            git::run(&root, &["show", &format!(":{path}")]).ok()
        });
        cx.spawn(async move |this, cx| {
            let base = base.await.map(|text| Arc::from(text.replace("\r\n", "\n")));
            this.update(cx, |this, cx| {
                if this.base != base || this.blame.is_none() {
                    this.base = base;
                    this.diff(Duration::ZERO, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn diff(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(base) = self.base.clone() else {
            self.hunks.clear();
            return;
        };
        self.hunk_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(rope) = this.update(cx, |this, _| this.buffer.rope.clone()) else {
                return;
            };
            let hunks = cx
                .background_executor()
                .spawn(async move { git::hunks(&base, &rope.to_string()) })
                .await;
            this.update(cx, |this, cx| {
                this.hunks = hunks;
                cx.notify();
            })
            .ok();
        }));
        if settings::flag("inline_blame", cx) && self.buffer.len() < SYNC_PARSE_LIMIT * 10 {
            self.load_blame(delay * 4, cx);
        }
    }

    fn load_blame(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let Some((root, path)) = git
            .root
            .clone()
            .zip(self.path.as_ref().and_then(|path| git.relative(path)))
        else {
            return;
        };
        self.blame_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok((version, text)) =
                this.update(cx, |this, _| (this.buffer.version, this.buffer.disk_text()))
            else {
                return;
            };
            let lines = cx
                .background_executor()
                .spawn(async move { git::blame(&root, &path, text) })
                .await;
            this.update(cx, |this, cx| {
                this.blame = lines.ok().map(|lines| (version, lines));
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn blame_at(&self, line: usize, cx: &App) -> Option<&Arc<Blame>> {
        let (version, lines) = self.blame.as_ref()?;
        (settings::flag("inline_blame", cx) && *version == self.buffer.version)
            .then(|| lines.get(line))
            .flatten()
    }

    fn load_diagnostics(&mut self, cx: &mut Context<Self>) {
        if let (Some(lsp), Some(path)) = (&self.lsp, &self.path) {
            let mut items: Vec<_> = lsp
                .read(cx)
                .diagnostics(path)
                .into_iter()
                .map(|item| (self.buffer.lsp_range(&item.range), item))
                .collect();
            items.sort_by_key(|(range, item)| (range.start, item.severity));
            self.diagnostics = items;
            cx.notify();
        }
    }

    pub fn head(&self) -> usize {
        self.vim.as_ref().and_then(|vim| vim.head()).unwrap_or(
            self.buffer
                .selections
                .last()
                .map_or(0, |selection| selection.head),
        )
    }

    pub fn position(&self) -> (usize, usize) {
        let head = self.head();
        let line = self.buffer.line_of(head);
        let column = self
            .buffer
            .slice(self.buffer.line_start(line)..head)
            .len_chars();
        (line + 1, column + 1)
    }

    pub fn selected_text(&self) -> Option<String> {
        let parts: Vec<_> = self
            .buffer
            .selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| self.buffer.slice(selection.range()).to_string())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    pub fn select(&mut self, selections: Vec<Selection>, reveal: Reveal, cx: &mut Context<Self>) {
        self.buffer.selections = selections;
        self.buffer.normalize();
        self.goals.clear();
        self.moved(cx);
        self.reveal = Some(reveal);
    }

    pub fn go_to(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let start = self.buffer.clip(range.start);
        let head = self.buffer.clip(range.end);
        let head = if self.vim.is_some() { start } else { head };
        self.select(
            vec![Selection {
                anchor: start,
                head,
            }],
            Reveal::Center,
            cx,
        );
    }

    pub fn go_to_line(&mut self, line: usize, column: usize, cx: &mut Context<Self>) {
        let line = line.saturating_sub(1).min(self.buffer.line_count() - 1);
        let text = self.buffer.line(line);
        let offset = text
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(text.len(), |(ix, _)| ix);
        let at = self.buffer.line_start(line) + offset;
        self.go_to(at..at, cx);
    }

    fn fold_lines(
        &mut self,
        lines: impl IntoIterator<Item = (usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        let mut folds = self.buffer.folds.clone();
        for (header, end) in lines {
            let fold = (self.buffer.line_end(header), self.buffer.line_end(end));
            if !folds.contains(&fold) {
                folds.push(fold);
            }
        }
        self.buffer.set_folds(folds);
        for selection in &mut self.buffer.selections {
            let line = self.buffer.rope.byte_to_line(selection.head);
            if let Some(hidden) = self.buffer.hidden.containing(line) {
                let at = self.buffer.rope.line_to_byte(hidden.start) - 1;
                *selection = Selection::caret(at);
            }
        }
        self.buffer.normalize();
        self.completion = None;
        self.popup = None;
        cx.notify();
    }

    fn unfold_where(
        &mut self,
        remove: impl Fn(usize, usize) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let before = self.buffer.folds.len();
        let folds: Vec<_> = self
            .buffer
            .folds
            .iter()
            .copied()
            .filter(|(header, end)| {
                !remove(self.buffer.line_of(*header), self.buffer.line_of(*end))
            })
            .collect();
        let changed = folds.len() != before;
        if changed {
            self.buffer.set_folds(folds);
            cx.notify();
        }
        changed
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.buffer
            .hidden
            .containing(line + 1)
            .is_some_and(|hidden| hidden.start == line + 1)
    }

    pub fn toggle_fold(&mut self, line: usize, cx: &mut Context<Self>) {
        if !self.unfold_where(|header, _| header == line, cx) {
            let region = folds::regions(&self.buffer.rope)
                .into_iter()
                .find(|region| region.header == line);
            self.fold_lines(region.map(|region| (region.header, region.end)), cx);
        }
    }

    pub fn fold_here(&mut self, deep: bool, cx: &mut Context<Self>) {
        let regions = folds::regions(&self.buffer.rope);
        let lines: Vec<usize> = self
            .buffer
            .selections
            .iter()
            .map(|selection| self.buffer.line_of(selection.head))
            .collect();
        let mut found = Vec::new();
        for line in lines {
            let around = regions.iter().filter(|region| {
                region.header <= line && line <= region.end && !self.is_folded(region.header)
            });
            if let Some(region) = around.max_by_key(|region| region.level) {
                let inner = regions.iter().filter(|other| {
                    deep && other.header > region.header && other.end <= region.end
                });
                found.extend(
                    std::iter::once(region)
                        .chain(inner)
                        .map(|region| (region.header, region.end)),
                );
            }
        }
        self.fold_lines(found, cx);
    }

    pub fn unfold_here(&mut self, deep: bool, cx: &mut Context<Self>) {
        let lines: Vec<usize> = self
            .buffer
            .selections
            .iter()
            .map(|selection| self.buffer.line_of(selection.head))
            .collect();
        let spans: Vec<(usize, usize)> = self
            .buffer
            .folds
            .iter()
            .map(|(header, end)| (self.buffer.line_of(*header), self.buffer.line_of(*end)))
            .filter(|(header, _)| lines.contains(header))
            .collect();
        self.unfold_where(
            |header, end| {
                spans.iter().any(|span| {
                    *span == (header, end) || (deep && span.0 <= header && end <= span.1)
                })
            },
            cx,
        );
    }

    pub fn fold_all(&mut self, cx: &mut Context<Self>) {
        let regions = folds::regions(&self.buffer.rope);
        self.fold_lines(
            regions
                .into_iter()
                .map(|region| (region.header, region.end)),
            cx,
        );
        self.reveal = Some(Reveal::Nearest);
    }

    pub fn unfold_all(&mut self, cx: &mut Context<Self>) {
        self.unfold_where(|_, _| true, cx);
        self.reveal = Some(Reveal::Nearest);
    }

    pub fn fold_level(&mut self, level: usize, cx: &mut Context<Self>) {
        let line = self.buffer.line_of(self.head());
        let regions = folds::regions(&self.buffer.rope);
        let kept = regions.iter().filter(|region| {
            region.level == level && !(region.header < line && line <= region.end)
        });
        let kept: Vec<_> = kept.map(|region| (region.header, region.end)).collect();
        self.fold_lines(kept, cx);
        self.reveal = Some(Reveal::Nearest);
    }

    pub fn moved(&mut self, cx: &mut Context<Self>) {
        if let Some(vim) = &mut self.vim {
            vim.settle(&mut self.buffer);
        }
        if self.buffer.hidden.total() > 0 {
            let lines: Vec<usize> = self
                .buffer
                .selections
                .iter()
                .map(|selection| self.buffer.line_of(selection.head))
                .collect();
            self.unfold_where(
                |header, end| lines.iter().any(|line| header < *line && *line <= end),
                cx,
            );
        }
        let together = self.results.is_some() && self.buffer.selections.len() > 1;
        self.reveal = (!together).then_some(Reveal::Nearest);
        self.popup_task = None;
        self.popup = self.popup.take().filter(|popup| popup.signature);
        self.marked = None;
        self.follow_ghost(cx);
        self.blink(cx);
        cx.notify();
    }

    pub fn blink(&mut self, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        self.blink_on = true;
        if self.blink_task.is_some() {
            return;
        }
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let active = this.update(cx, |this, cx| {
                    let idle = this.last_input.elapsed();
                    this.blink_on = idle < BLINK
                        || !this.blink_on
                        || idle > BLINK * 20
                        || !settings::flag("cursor_blink", cx);
                    if idle > BLINK * 20 {
                        this.blink_task = None;
                    }
                    cx.notify();
                    this.blink_task.is_some()
                });
                if !active.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    pub fn motion(&mut self, motion: Motion, extend: bool, cx: &mut Context<Self>) {
        if !extend
            && let Motion::Up(1) | Motion::Down(1) = motion
            && let Some(completion) = &mut self.completion
        {
            let count = completion.items.len();
            let step = if matches!(motion, Motion::Up(_)) {
                count - 1
            } else {
                1
            };
            completion.selected = (completion.selected + step) % count;
            completion
                .scroll
                .scroll_to_item(completion.selected, gpui::ScrollStrategy::Top);
            cx.notify();
            return;
        }
        let vertical = matches!(motion, Motion::Up(_) | Motion::Down(_));
        if vertical && self.goals.len() != self.buffer.selections.len() {
            self.goals = self
                .buffer
                .selections
                .iter()
                .map(|selection| self.column(selection.head))
                .collect();
        }
        let goals = std::mem::take(&mut self.goals);
        let selections: Vec<_> = self
            .buffer
            .selections
            .iter()
            .enumerate()
            .map(|(ix, selection)| {
                let collapse = !extend && !selection.is_empty();
                let head = match motion {
                    Motion::Left if collapse => selection.range().start,
                    Motion::Right if collapse => selection.range().end,
                    _ => self.target(selection.head, motion, goals.get(ix).copied()),
                };
                let head = match self.buffer.hidden.containing(self.buffer.line_of(head)) {
                    Some(hidden)
                        if head > selection.head && hidden.end < self.buffer.line_count() =>
                    {
                        self.buffer.line_start(hidden.end)
                    }
                    Some(hidden) => self.buffer.line_end(hidden.start - 1),
                    None => head,
                };
                Selection {
                    anchor: if extend { selection.anchor } else { head },
                    head,
                }
            })
            .collect();
        self.buffer.selections = selections;
        self.buffer.normalize();
        if vertical && goals.len() == self.buffer.selections.len() {
            self.goals = goals;
        }
        self.completion = None;
        self.moved(cx);
    }

    fn column(&self, at: usize) -> usize {
        let line = self.buffer.line_start(self.buffer.line_of(at));
        self.buffer
            .slice(line..at)
            .chars()
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum()
    }

    fn at_column(&self, line: usize, column: usize) -> usize {
        let mut used = 0;
        let mut at = self.buffer.line_start(line);
        let end = self.buffer.line_end(line);
        while at < end && used < column {
            used += if self.buffer.char_after(at) == Some('\t') {
                4
            } else {
                1
            };
            at = self.buffer.next(at);
        }
        at
    }

    fn target(&self, at: usize, motion: Motion, goal: Option<usize>) -> usize {
        let buffer = &self.buffer;
        let line = buffer.line_of(at);
        match motion {
            Motion::Left => buffer.previous(at),
            Motion::Right => buffer.next(at),
            Motion::WordLeft => buffer.word_left(at),
            Motion::WordRight => buffer.word_right(at),
            Motion::Up(_) if line == 0 => 0,
            Motion::Up(count) => {
                let row = buffer.hidden.row(line).saturating_sub(count);
                self.at_column(buffer.hidden.line(row), goal.unwrap_or(0))
            }
            Motion::Down(_) if buffer.hidden.row(line) + 1 >= buffer.row_count() => {
                buffer.line_end(line)
            }
            Motion::Down(count) => {
                let row = (buffer.hidden.row(line) + count).min(buffer.row_count() - 1);
                self.at_column(buffer.hidden.line(row), goal.unwrap_or(0))
            }
            Motion::Home => {
                let start = buffer.line_start(line);
                let text = buffer.line(line);
                let first = start + text.len() - text.trim_start().len();
                if at == first { start } else { first }
            }
            Motion::End => buffer.line_end(line),
            Motion::Start => 0,
            Motion::Finish => buffer.len(),
        }
    }

    pub fn page(&self) -> usize {
        self.layout
            .as_ref()
            .map_or(20, |layout| layout.visible_lines().saturating_sub(2).max(1))
    }

    pub fn change(
        &mut self,
        edits: Vec<(Range<usize>, String)>,
        after: Option<Vec<Selection>>,
        typing: bool,
        cx: &mut Context<Self>,
    ) {
        if !edits.is_empty() && !self.readonly {
            self.buffer.edit(edits, after, typing);
            self.edited(cx);
        }
    }

    pub fn edited(&mut self, cx: &mut Context<Self>) {
        self.buffer.refresh_folds();
        self.move_breaks(cx);
        self.see_tests(cx);
        self.find_conflicts();
        self.parse(cx);
        let changes = std::mem::take(&mut self.buffer.lsp_changes);
        if let (Some(lsp), Some(path)) = (&self.lsp, &self.path) {
            let (version, rope) = (self.buffer.version, self.buffer.rope.clone());
            lsp.update(cx, |lsp, cx| lsp.change(path, version, rope, changes, cx));
        }
        self.goals.clear();
        self.color_results(cx);
        self.diff(Duration::from_millis(150), cx);
        self.search(cx);
        self.vim_refresh(cx);
        self.moved(cx);
        cx.emit(EditorEvent::Changed);
    }

    pub fn see_tests(&mut self, cx: &mut Context<Self>) {
        let (Some(tests), Some(path)) = (&self.tests, &self.path) else {
            return;
        };
        let clean = !self.buffer.is_dirty();
        let rope = &self.buffer.rope;
        let proof = tests.read(cx).proof(path, || rope.to_string(), clean);
        if proof != self.proof {
            self.proof = proof;
            cx.notify();
        }
    }

    pub fn see_debugger(&mut self, debugger: &Entity<Debugger>, cx: &mut Context<Self>) {
        let Some(path) = &self.path else { return };
        let debugger = debugger.read(cx);
        let last = self.buffer.line_count() - 1;
        let mut marks = Marks {
            breaks: debugger.breaks_in(path).to_vec(),
            at: debugger.place(path).filter(|(line, _)| *line <= last),
            active: debugger.is_active(),
            beside: Vec::new(),
        };
        if let Some((line, _)) = marks.at.filter(|_| settings::flag("inline_values", cx)) {
            let (rope, locals) = (&self.buffer.rope, debugger.locals());
            let path = self.buffer.syntax.path(rope, self.buffer.line_end(line));
            let start = path
                .iter()
                .rfind(|symbol| symbol.function)
                .map_or(line, |symbol| self.buffer.line_of(symbol.at));
            marks.beside = (start.max(line.saturating_sub(400))..=line)
                .filter_map(|line| {
                    let text = rope.line(line).to_string();
                    Some((line, crate::debug::values_beside(&text, &locals)?))
                })
                .collect();
        }
        if marks != self.debug {
            self.buffer.breaks = marks
                .breaks
                .iter()
                .map(|one| self.buffer.line_start(one.line.min(last)))
                .collect();
            self.debug = marks;
            cx.notify();
        }
    }

    fn move_breaks(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<_> = self
            .buffer
            .breaks
            .iter()
            .map(|at| self.buffer.line_of(*at))
            .collect();
        if lines
            .iter()
            .ne(self.debug.breaks.iter().map(|one| &one.line))
            && let (Some(debugger), Some(path)) = (self.debugger.clone(), &self.path)
        {
            debugger.update(cx, |debugger, cx| debugger.move_breaks(path, &lines, cx));
        }
    }

    fn find_conflicts(&mut self) {
        let shown = self
            .form
            .as_ref()
            .is_some_and(|form| form.name == conflicts::NAME);
        if shown || !self.conflicts.is_empty() {
            self.conflicts = conflicts::find(&self.buffer.rope.to_string());
        }
    }

    pub fn resolve(&mut self, conflict: &Conflict, text: String, cx: &mut Context<Self>) {
        let now = conflicts::find(&self.buffer.rope.to_string());
        let fresh = now.iter().any(|one| {
            one.lines == conflict.lines
                && one.current == conflict.current
                && one.incoming == conflict.incoming
        });
        if fresh {
            let start = self.buffer.line_start(conflict.lines.start);
            let end = if conflict.lines.end < self.buffer.line_count() {
                self.buffer.line_start(conflict.lines.end)
            } else {
                self.buffer.len()
            };
            let after = Some(vec![Selection::caret(start)]);
            self.change(vec![(start..end, text)], after, false, cx);
        }
    }

    pub fn keep(&mut self, keep: conflicts::Keep, cx: &mut Context<Self>) {
        let found = conflicts::at_caret(&self.buffer, &self.conflicts).cloned();
        match found.and_then(|one| Some((one.kept(keep)?, one))) {
            Some((text, one)) => self.resolve(&one, text, cx),
            None => cx.emit(EditorEvent::Message(
                "Put the cursor inside a conflict first".into(),
            )),
        }
    }

    pub fn step_conflict(&mut self, back: bool, cx: &mut Context<Self>) {
        let line = self.buffer.line_of(self.head());
        let starts = || self.conflicts.iter().map(|one| one.lines.start);
        let next = if back {
            starts()
                .rev()
                .find(|start| *start < line)
                .or(starts().next_back())
        } else {
            starts().find(|start| *start > line).or(starts().next())
        };
        match next {
            Some(line) => self.go_to_line(line + 1, 1, cx),
            None => cx.emit(EditorEvent::Message("No conflicts in this file".into())),
        }
    }

    fn each(
        &mut self,
        typing: bool,
        cx: &mut Context<Self>,
        edit: impl Fn(&Self, Selection) -> (Range<usize>, String),
    ) {
        let edits: Vec<_> = self
            .buffer
            .selections
            .iter()
            .map(|selection| edit(self, *selection))
            .collect();
        self.change(edits, None, typing, cx);
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        if let Some(typed) = single {
            let close = settings::flag("auto_close", cx);
            if close && self.type_pair(typed, cx) {
                self.after_typing(typed, cx);
                return;
            }
            if !self.edit_twin(text, None, cx) {
                self.each(true, cx, |this, selection| {
                    this.typed_edit(selection, typed)
                });
            }
            if close && typed == '>' {
                self.close_tag(cx);
            }
            self.after_typing(typed, cx);
        } else {
            self.each(false, cx, |_, selection| {
                (selection.range(), text.to_string())
            });
        }
    }

    fn typed_edit(&self, selection: Selection, typed: char) -> (Range<usize>, String) {
        let range = selection.range();
        let start = self.buffer.line_start(self.buffer.line_of(range.start));
        if matches!(typed, '}' | ')' | ']') && range.start > start {
            let before = self.buffer.slice(start..range.start).to_string();
            if before.trim().is_empty() {
                let keep = before.strip_suffix(&self.buffer.indent).unwrap_or(&before);
                return (start..range.end, format!("{keep}{typed}"));
            }
        }
        (range, typed.to_string())
    }

    fn type_pair(&mut self, typed: char, cx: &mut Context<Self>) -> bool {
        const PAIRS: [(char, char); 6] = [
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('"', '"'),
            ('\'', '\''),
            ('`', '`'),
        ];
        let selections = &self.buffer.selections;
        let quote = matches!(typed, '"' | '\'' | '`');
        let carets = selections.iter().all(|selection| selection.is_empty());
        if carets
            && PAIRS.iter().any(|pair| pair.1 == typed)
            && selections
                .iter()
                .all(|selection| self.buffer.char_after(selection.head) == Some(typed))
        {
            let moved = selections
                .iter()
                .map(|selection| Selection::caret(self.buffer.next(selection.head)))
                .collect();
            self.select(moved, Reveal::Nearest, cx);
            return true;
        }
        let Some((_, close)) = PAIRS.into_iter().find(|pair| pair.0 == typed) else {
            return false;
        };
        if selections.iter().all(|selection| !selection.is_empty()) {
            let mut shift = 0;
            let after = selections
                .iter()
                .map(|selection| {
                    shift += 1;
                    let moved = Selection {
                        anchor: selection.anchor + shift,
                        head: selection.head + shift,
                    };
                    shift += 1;
                    moved
                })
                .collect();
            let edits = selections
                .iter()
                .map(|selection| {
                    let range = selection.range();
                    (
                        range.clone(),
                        format!("{typed}{}{close}", self.buffer.slice(range)),
                    )
                })
                .collect();
            self.change(edits, Some(after), false, cx);
            return true;
        }
        let fits = carets
            && selections.iter().all(|selection| {
                let after = self.buffer.char_after(selection.head);
                let before = self.buffer.char_before(selection.head);
                after.is_none_or(|c| c.is_whitespace() || ")]}>;,".contains(c))
                    && !(quote && before.is_some_and(|c| is_word(c) || c == typed))
            });
        if !fits {
            return false;
        }
        let after = selections
            .iter()
            .enumerate()
            .map(|(ix, selection)| Selection::caret(selection.head + ix * 2 + 1))
            .collect();
        let edits = selections
            .iter()
            .map(|selection| (selection.range(), format!("{typed}{close}")))
            .collect();
        self.change(edits, Some(after), true, cx);
        true
    }

    fn edit_twin(&mut self, text: &str, back: Option<usize>, cx: &mut Context<Self>) -> bool {
        const LARGE: usize = 300_000;
        let [selection] = self.buffer.selections.as_slice() else {
            return false;
        };
        let mut range = selection.range();
        if let Some(back) = back.filter(|_| range.is_empty()) {
            range = back.min(range.start)..back.max(range.start);
        }
        if !tags::has_tags(self.buffer.lang.id)
            || !text.chars().all(tags::in_name)
            || range.is_empty() && text.is_empty()
            || self.buffer.len() > LARGE
            || !settings::flag("linked_tags", cx)
        {
            return false;
        }
        let whole = self.buffer.rope.to_string();
        let kept = self
            .emptied
            .take()
            .filter(|(version, own, _)| *version == self.buffer.version && range == (*own..*own))
            .map(|(_, own, other)| (own..own, other..other));
        let Some((own, other)) = kept.or_else(|| tags::twin(&whole, range.start)) else {
            return false;
        };
        if range.start < own.start || range.end > own.end {
            return false;
        }
        let from = other.start + (range.start - own.start);
        let second = from..from + range.len();
        let grown = text.len() as isize - range.len() as isize;
        let moved =
            |at: usize, first: bool| at.saturating_add_signed(if first { 0 } else { grown });
        let first = own.start < other.start;
        let head = moved(range.start, first) + text.len();
        let gone = range == own && text.is_empty();
        let places = (moved(own.start, first), moved(other.start, !first));
        self.change(
            vec![(range, text.into()), (second, text.into())],
            Some(vec![Selection::caret(head)]),
            true,
            cx,
        );
        self.emptied = gone.then_some((self.buffer.version, places.0, places.1));
        true
    }

    fn close_tag(&mut self, cx: &mut Context<Self>) {
        let head = self.head();
        if self.buffer.selections.len() != 1 || !tags::has_tags(self.buffer.lang.id) {
            return;
        }
        let start = self.buffer.clip(head.saturating_sub(2000));
        let before = self.buffer.slice(start..head).to_string();
        let Some(tag) = before.rfind('<').map(|ix| &before[ix + 1..]) else {
            return;
        };
        let name: String = tag
            .chars()
            .take_while(|c| c.is_alphanumeric() || "-:.".contains(*c))
            .collect();
        let body = &tag[name.len()..tag.len() - 1];
        let quotes = body.matches('"').count() % 2 == 1;
        let skip = name.is_empty()
            || tags::is_void(&name)
            || body.ends_with(['/', '=', '-'])
            || quotes
            || !(body.is_empty() || body.starts_with(char::is_whitespace));
        if !skip {
            self.change(
                vec![(head..head, format!("</{name}>"))],
                Some(vec![Selection::caret(head)]),
                true,
                cx,
            );
        }
    }

    fn suggest_settings(&self) -> Option<(usize, Vec<(Value, Option<lsp::Provider>)>)> {
        let schema =
            schema::current().filter(|_| self.path.as_ref() == Some(&settings::settings_path()))?;
        let text = self.buffer.rope.to_string();
        let spot = schema::spot(&text, self.head())?;
        Some((
            spot.start,
            schema::suggest(&schema, &spot)
                .into_iter()
                .map(|item| (item, None))
                .collect(),
        ))
    }

    fn after_typing(&mut self, typed: char, cx: &mut Context<Self>) {
        let auto = settings::flag("autocomplete", cx);
        if auto && typed == '"' && self.path.as_ref() == Some(&settings::settings_path()) {
            self.completion = None;
            return self.complete(None, cx);
        }
        let Some((lsp, path)) = self.lsp.clone().zip(self.path.clone()) else {
            if auto && is_word(typed) {
                self.complete(None, cx);
            }
            return;
        };
        let typed_text = typed.to_string();
        if is_word(typed) {
            if self.completion.is_some() {
                self.filter_completion(cx);
            } else if auto {
                self.complete(None, cx);
            }
        } else if auto
            && lsp
                .read(cx)
                .triggers(&path, "completionProvider")
                .contains(&typed_text)
        {
            self.completion = None;
            self.complete(Some(typed_text.clone()), cx);
        } else {
            self.completion = None;
            self.completion_task = None;
        }
        if typed == ')' {
            self.popup = None;
        } else if lsp
            .read(cx)
            .triggers(&path, "signatureHelpProvider")
            .contains(&typed_text)
        {
            self.signature(cx);
        }
    }

    pub fn newline(&mut self, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let mut after = Vec::new();
        let mut shift = 0isize;
        let edits: Vec<_> = self
            .buffer
            .selections
            .iter()
            .map(|selection| {
                let range = selection.range();
                let start = self.buffer.line_start(self.buffer.line_of(range.start));
                let before = self.buffer.slice(start..range.start).to_string();
                let indent: String = before
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let opened = before.trim_end().chars().last();
                let next = self.buffer.char_after(range.end);
                let python =
                    opened == Some(':') && matches!(self.buffer.lang.id, "python" | "yaml");
                let tag = opened == Some('>')
                    && next == Some('<')
                    && self.buffer.char_after(range.end + 1) == Some('/');
                let opens = matches!(opened, Some('{' | '[' | '(')) || python || tag;
                let mut text = format!("\n{indent}");
                if opens {
                    text.push_str(&self.buffer.indent);
                }
                let caret = (range.start as isize + shift) as usize + text.len();
                let closes = matches!(
                    (opened, next),
                    (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
                );
                if closes || tag {
                    text.push_str(&format!("\n{indent}"));
                }
                after.push(Selection::caret(caret));
                shift += text.len() as isize - range.len() as isize;
                (range, text)
            })
            .collect();
        self.change(edits, Some(after), false, cx);
    }

    pub fn newline_beside(&mut self, above: bool, cx: &mut Context<Self>) {
        let line = self.buffer.line_of(self.head());
        if above && line == 0 {
            self.change(
                vec![(0..0, "\n".into())],
                Some(vec![Selection::caret(0)]),
                false,
                cx,
            );
            return;
        }
        let at = self.buffer.line_end(if above { line - 1 } else { line });
        self.buffer.selections = vec![Selection::caret(at)];
        self.completion = None;
        self.newline(cx);
    }

    pub fn delete(&mut self, motion: Motion, cx: &mut Context<Self>) {
        let back = self.target(self.head(), motion, None);
        if self.edit_twin("", Some(back), cx) {
            return;
        }
        let pairs = ["()", "[]", "{}", "\"\"", "''", "``"];
        self.each(true, cx, |this, selection| {
            if !selection.is_empty() {
                return (selection.range(), String::new());
            }
            let at = selection.head;
            let mut other = this.target(at, motion, None);
            if matches!(motion, Motion::Left) {
                let start = this.buffer.line_start(this.buffer.line_of(at));
                let before = this.buffer.slice(start..at).to_string();
                let unit = this.buffer.indent.len();
                if !before.is_empty() && unit > 1 && before.bytes().all(|byte| byte == b' ') {
                    other = at - ((before.len() - 1) % unit + 1);
                }
                let around = this.buffer.slice(other..this.buffer.next(at)).to_string();
                if pairs.contains(&around.as_str()) {
                    return (other..this.buffer.next(at), String::new());
                }
            }
            (at.min(other)..at.max(other), String::new())
        });
        if self.completion.is_some() {
            self.filter_completion(cx);
        }
    }

    fn lines(&self) -> Vec<Range<usize>> {
        let mut blocks: Vec<Range<usize>> = Vec::new();
        for selection in &self.buffer.selections {
            let range = selection.range();
            let first = self.buffer.line_of(range.start);
            let mut last = self.buffer.line_of(range.end);
            if last > first && range.end == self.buffer.line_start(last) {
                last -= 1;
            }
            match blocks.last_mut() {
                Some(block) if first <= block.end => block.end = block.end.max(last),
                _ => blocks.push(first..last),
            }
        }
        blocks
    }

    fn edit_lines(&mut self, edits: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) {
        let shift = |at: usize, sticky: bool| {
            let mut moved = at as isize;
            for (range, text) in &edits {
                if range.end < at || (range.end == at && (!range.is_empty() || sticky)) {
                    moved += text.len() as isize - range.len() as isize;
                } else if range.start < at {
                    moved = moved.min((range.start + text.len()) as isize);
                }
            }
            moved as usize
        };
        let after = self
            .buffer
            .selections
            .iter()
            .map(|selection| {
                let caret = selection.is_empty();
                let range = selection.range();
                let (start, end) = (shift(range.start, caret), shift(range.end, true));
                if selection.head < selection.anchor {
                    Selection {
                        anchor: end,
                        head: start,
                    }
                } else {
                    Selection {
                        anchor: start,
                        head: end,
                    }
                }
            })
            .collect();
        self.change(edits, Some(after), false, cx);
    }

    pub fn indent(&mut self, cx: &mut Context<Self>) {
        if self.accept_ghost(false, cx) || self.accept_completion(cx) {
            return;
        }
        if self.buffer.selections.iter().all(|selection| {
            let range = selection.range();
            self.buffer.line_of(range.start) == self.buffer.line_of(range.end)
        }) {
            let unit = self.buffer.indent.clone();
            self.each(true, cx, |this, selection| {
                let range = selection.range();
                let text = if unit == "\t" {
                    unit.clone()
                } else {
                    " ".repeat(unit.len() - this.column(range.start) % unit.len())
                };
                (range, text)
            });
            return;
        }
        let edits = self
            .lines()
            .into_iter()
            .flat_map(|block| block.start..=block.end)
            .filter(|line| self.buffer.line_end(*line) > self.buffer.line_start(*line))
            .map(|line| {
                let start = self.buffer.line_start(line);
                (start..start, self.buffer.indent.clone())
            })
            .collect();
        self.edit_lines(edits, cx);
    }

    pub fn outdent(&mut self, cx: &mut Context<Self>) {
        let edits = self
            .lines()
            .into_iter()
            .flat_map(|block| block.start..=block.end)
            .filter_map(|line| {
                let start = self.buffer.line_start(line);
                let text = self.buffer.line(line);
                let spaces = text.len() - text.trim_start_matches(' ').len();
                let remove = if text.starts_with('\t') {
                    1
                } else {
                    spaces.min(self.buffer.indent.len().max(2))
                };
                (remove > 0).then(|| (start..start + remove, String::new()))
            })
            .collect();
        self.edit_lines(edits, cx);
    }

    pub fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let (open, close) = self.buffer.lang.comment;
        if open.is_empty() {
            return;
        }
        let lines: Vec<(usize, String)> = self
            .lines()
            .into_iter()
            .flat_map(|block| block.start..=block.end)
            .map(|line| (self.buffer.line_start(line), self.buffer.line(line)))
            .filter(|(_, text)| !text.trim().is_empty())
            .collect();
        let commented = lines
            .iter()
            .all(|(_, text)| text.trim_start().starts_with(open));
        let column = lines
            .iter()
            .map(|(_, text)| text.len() - text.trim_start().len())
            .min()
            .unwrap_or(0);
        let mut edits = Vec::new();
        for (start, text) in lines {
            let end = start + text.trim_end().len();
            if commented {
                let at = start + text.len() - text.trim_start().len();
                let inner = &text[at - start + open.len()..];
                edits.push((
                    at..at + open.len() + inner.starts_with(' ') as usize,
                    String::new(),
                ));
                if !close.is_empty()
                    && text.trim_end().ends_with(close)
                    && end - close.len() > at + open.len()
                {
                    let before = text.trim_end().strip_suffix(close).unwrap_or_default();
                    let from = end - close.len() - before.ends_with(' ') as usize;
                    edits.push((from.max(at + open.len() + 1)..end, String::new()));
                }
            } else {
                edits.push((start + column..start + column, format!("{open} ")));
                if !close.is_empty() {
                    edits.push((end..end, format!(" {close}")));
                }
            }
        }
        self.edit_lines(edits, cx);
    }

    pub fn move_lines(&mut self, down: bool, cx: &mut Context<Self>) {
        let blocks = self.lines();
        let last = self.buffer.line_count() - 1;
        if blocks.iter().any(|block| {
            if down {
                block.end >= last
            } else {
                block.start == 0
            }
        }) {
            return;
        }
        let mut edits = Vec::new();
        let mut moves = Vec::new();
        for block in blocks {
            let start = self.buffer.line_start(block.start);
            let end = self.buffer.line_end(block.end);
            let body = self.buffer.slice(start..end).to_string();
            if down {
                let next = self.buffer.line(block.end + 1);
                moves.push((start..end, next.len() as isize + 1));
                edits.push((
                    start..self.buffer.line_end(block.end + 1),
                    format!("{next}\n{body}"),
                ));
            } else {
                let previous = self.buffer.line(block.start - 1);
                moves.push((start..end, -(previous.len() as isize + 1)));
                edits.push((
                    self.buffer.line_start(block.start - 1)..end,
                    format!("{body}\n{previous}"),
                ));
            }
        }
        let shift = |at: usize| {
            let by = moves
                .iter()
                .find(|(range, _)| range.start <= at && at <= range.end)
                .map_or(0, |(_, by)| *by);
            (at as isize + by) as usize
        };
        let after = self
            .buffer
            .selections
            .iter()
            .map(|selection| Selection {
                anchor: shift(selection.anchor),
                head: shift(selection.head),
            })
            .collect();
        self.change(edits, Some(after), false, cx);
    }

    pub fn duplicate(&mut self, down: bool, cx: &mut Context<Self>) {
        let mut shift = 0;
        let mut after = Vec::new();
        let blocks = self.lines();
        let edits = blocks
            .iter()
            .map(|block| {
                let start = self.buffer.line_start(block.start);
                let end = self.buffer.line_end(block.end);
                let text = format!("{}\n", self.buffer.slice(start..end));
                let offset = shift + if down { text.len() } else { 0 };
                for selection in &self.buffer.selections {
                    if (start..=end).contains(&selection.head) {
                        after.push(Selection {
                            anchor: selection.anchor + offset,
                            head: selection.head + offset,
                        });
                    }
                }
                shift += text.len();
                (start..start, text)
            })
            .collect();
        self.change(edits, Some(after), false, cx);
    }

    pub fn delete_lines(&mut self, cx: &mut Context<Self>) {
        let edits = self
            .lines()
            .into_iter()
            .map(|block| {
                let start = self.buffer.line_start(block.start);
                if block.end + 1 < self.buffer.line_count() {
                    (start..self.buffer.line_start(block.end + 1), String::new())
                } else {
                    (start.saturating_sub(1)..self.buffer.len(), String::new())
                }
            })
            .collect();
        self.change(edits, None, false, cx);
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            if cut {
                self.each(false, cx, |_, selection| (selection.range(), String::new()));
            }
            return;
        }
        let text: String = self
            .lines()
            .into_iter()
            .map(|block| {
                format!(
                    "{}\n",
                    self.buffer.slice(
                        self.buffer.line_start(block.start)..self.buffer.line_end(block.end)
                    )
                )
            })
            .collect();
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, "line".into()));
        if cut {
            self.delete_lines(cx);
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text().map(|text| text.replace("\r\n", "\n")) else {
            return;
        };
        let whole = item.metadata().is_some_and(|data| data == "line");
        if whole
            && self
                .buffer
                .selections
                .iter()
                .all(|selection| selection.is_empty())
        {
            let edits = self
                .buffer
                .selections
                .iter()
                .map(|selection| {
                    let start = self.buffer.line_start(self.buffer.line_of(selection.head));
                    (start..start, text.clone())
                })
                .collect();
            self.edit_lines(edits, cx);
            return;
        }
        let lines: Vec<&str> = text.lines().collect();
        let count = self.buffer.selections.len();
        let edits = self
            .buffer
            .selections
            .iter()
            .enumerate()
            .map(|(ix, selection)| {
                let part = if count > 1 && lines.len() == count {
                    lines[ix]
                } else {
                    &text
                };
                (selection.range(), part.to_string())
            })
            .collect();
        self.change(edits, None, false, cx);
    }

    pub fn show_text(&mut self, text: &str, hunks: Vec<Hunk>, cx: &mut Context<Self>) {
        self.buffer.replace_all(text);
        self.edited(cx);
        if let Some(first) = hunks.first() {
            let line = first.lines.start.min(self.buffer.line_count() - 1);
            let at = Selection::caret(self.buffer.line_start(line));
            self.select(vec![at], Reveal::Nearest, cx);
        }
        self.hunks = hunks;
    }

    pub fn step_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let changed = if redo {
            self.buffer.redo()
        } else {
            self.buffer.undo()
        };
        if changed {
            self.completion = None;
            self.edited(cx);
        }
    }

    pub fn add_cursor(&mut self, below: bool, cx: &mut Context<Self>) {
        let edge = if below {
            self.buffer.selections.last()
        } else {
            self.buffer.selections.first()
        };
        let Some(head) = edge.map(|selection| selection.head) else {
            return;
        };
        let line = self.buffer.line_of(head);
        let next = if below {
            line + 1
        } else {
            line.wrapping_sub(1)
        };
        if next < self.buffer.line_count() {
            let at = self.at_column(next, self.column(head));
            let mut selections = self.buffer.selections.clone();
            selections.push(Selection::caret(at));
            self.select(selections, Reveal::Nearest, cx);
        }
    }

    pub fn select_line(&mut self, cx: &mut Context<Self>) {
        let selections = self
            .buffer
            .selections
            .iter()
            .map(|selection| {
                let range = selection.range();
                Selection {
                    anchor: self.buffer.line_start(self.buffer.line_of(range.start)),
                    head: self.buffer.line_start(self.buffer.line_of(range.end) + 1),
                }
            })
            .collect();
        self.select(selections, Reveal::Nearest, cx);
    }

    pub fn grow(&mut self, cx: &mut Context<Self>) {
        let now = self.buffer.selections.clone();
        let wider: Vec<_> = now
            .iter()
            .map(|selection| {
                let range = selection.range();
                let word = self.buffer.word_at(selection.head);
                let around = if range.is_empty() && !word.is_empty() {
                    Some(word)
                } else {
                    self.buffer.syntax.around(&range)
                };
                let range = around.unwrap_or(0..self.buffer.len());
                Selection {
                    anchor: range.start,
                    head: range.end,
                }
            })
            .collect();
        if self.grown.last().is_none_or(|(_, last)| *last != now) {
            self.grown.clear();
        }
        self.grown.push((now, wider.clone()));
        self.select(wider, Reveal::Nearest, cx);
    }

    pub fn shrink(&mut self, cx: &mut Context<Self>) {
        if let Some((before, _)) = self
            .grown
            .pop()
            .filter(|(_, after)| *after == self.buffer.selections)
        {
            self.select(before, Reveal::Nearest, cx);
        }
    }

    pub fn join_lines(&mut self, cx: &mut Context<Self>) {
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for block in self.lines() {
            for line in block.start..block.end.max(block.start + 1) {
                if line + 1 < self.buffer.line_count() {
                    let next = self.buffer.line(line + 1);
                    let kept = self.buffer.line(line).trim_end().len();
                    let lead = next.len() - next.trim_start().len();
                    let space = if next.trim().is_empty() || kept == 0 {
                        ""
                    } else {
                        " "
                    };
                    edits.push((
                        self.buffer.line_start(line) + kept
                            ..self.buffer.line_start(line + 1) + lead,
                        space.into(),
                    ));
                }
            }
        }
        edits.dedup_by(|b, a| a.0.end > b.0.start);
        if !edits.is_empty() {
            self.change(edits, None, false, cx);
        }
    }

    pub fn recase(&mut self, upper: Option<bool>, cx: &mut Context<Self>) {
        let ranges: Vec<_> = self
            .buffer
            .selections
            .iter()
            .map(|selection| {
                if selection.range().is_empty() {
                    self.buffer.word_at(selection.head)
                } else {
                    selection.range()
                }
            })
            .filter(|range| !range.is_empty())
            .collect();
        let texts: Vec<String> = ranges
            .iter()
            .map(|range| self.buffer.slice(range.clone()).to_string())
            .collect();
        let upper = upper.unwrap_or_else(|| {
            texts
                .iter()
                .any(|text| text.chars().any(char::is_lowercase))
        });
        let edits: Vec<_> = ranges
            .into_iter()
            .zip(texts)
            .map(|(range, text)| {
                (
                    range,
                    if upper {
                        text.to_uppercase()
                    } else {
                        text.to_lowercase()
                    },
                )
            })
            .collect();
        if !edits.is_empty() {
            let mut shift = 0isize;
            let after = edits
                .iter()
                .map(|(range, text)| {
                    let start = (range.start as isize + shift) as usize;
                    shift += text.len() as isize - range.len() as isize;
                    Selection {
                        anchor: start,
                        head: start + text.len(),
                    }
                })
                .collect();
            self.change(edits, Some(after), false, cx);
        }
    }

    pub fn cursors_at_line_ends(&mut self, cx: &mut Context<Self>) {
        let carets = self
            .lines()
            .into_iter()
            .flat_map(|block| block.start..=block.end)
            .map(|line| Selection::caret(self.buffer.line_end(line)))
            .collect();
        self.select(carets, Reveal::Nearest, cx);
    }

    pub fn scroll_lines(&mut self, by: f32, cx: &mut Context<Self>) {
        if let Some(height) = self.layout.as_ref().map(|layout| layout.line_height) {
            self.glide = None;
            let bottom = height * (self.buffer.row_count() - 1) as f32;
            self.scroll.y = (self.scroll.y + height * by).clamp(px(0.), bottom);
            cx.notify();
        }
    }

    pub fn select_next(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(last) = self.buffer.selections.last().copied() else {
            return;
        };
        let mut selections = self.buffer.selections.clone();
        let needle = if last.is_empty() {
            self.buffer.word_at(last.head)
        } else {
            last.range()
        };
        if needle.is_empty() {
            return;
        }
        if last.is_empty() {
            selections.pop();
            selections.push(Selection {
                anchor: needle.start,
                head: needle.end,
            });
            if !all {
                self.select(selections, Reveal::Nearest, cx);
                return;
            }
        }
        let text = self.buffer.rope.to_string();
        let word = &text[needle.clone()];
        let taken = |range: &Range<usize>| {
            selections
                .iter()
                .any(|selection| selection.range() == *range)
        };
        let found = text.match_indices(word).map(|(at, _)| at..at + word.len());
        let mut fresh: Vec<_> = found
            .filter(|range| !taken(range))
            .take(FIND_LIMIT)
            .collect();
        if !all {
            let next = fresh
                .iter()
                .position(|range| range.start >= needle.end)
                .unwrap_or(0);
            fresh = fresh.into_iter().skip(next).take(1).collect();
        }
        let target = fresh.last().cloned();
        selections.extend(fresh.into_iter().map(|range| Selection {
            anchor: range.start,
            head: range.end,
        }));
        self.select(selections, Reveal::Nearest, cx);
        if let Some(target) = target.filter(|_| !all)
            && let Some(at) = self
                .buffer
                .selections
                .iter()
                .position(|selection| selection.range() == target)
        {
            let newest = self.buffer.selections.remove(at);
            self.buffer.selections.push(newest);
        }
    }

    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_some()
            || self.ghost.take().is_some()
            || self.popup.take().is_some()
        {
            self.completion_task = None;
        } else if !self.close_find(window, cx) {
            let head = self.head();
            let alone = self.buffer.selections == [Selection::caret(head)];
            if alone && !self.leave_peek(false, window, cx) {
                cx.propagate();
            }
            self.buffer.selections = vec![Selection::caret(head)];
        }
        cx.notify();
    }

    pub fn go_to_bracket(&mut self, cx: &mut Context<Self>) {
        let head = self.head();
        if let Some((open, close)) = self.buffer.matching_bracket(head) {
            let at = if head == open || head == open + 1 {
                close
            } else {
                open
            };
            self.select(vec![Selection::caret(at)], Reveal::Nearest, cx);
        }
    }

    pub fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let line = self.buffer.line_of(self.head());
        let hunk = if forward {
            self.hunks
                .iter()
                .find(|hunk| hunk.lines.start > line)
                .or(self.hunks.first())
        } else {
            self.hunks
                .iter()
                .rev()
                .find(|hunk| hunk.lines.start < line)
                .or(self.hunks.last())
        };
        if let Some(line) = hunk.map(|hunk| hunk.lines.start) {
            self.go_to_line(line + 1, 1, cx);
        }
    }

    pub fn step_problem(&mut self, forward: bool, cx: &mut Context<Self>) {
        let head = self.head();
        let found = if forward {
            self.diagnostics
                .iter()
                .find(|(range, _)| range.start > head)
                .or(self.diagnostics.first())
        } else {
            self.diagnostics
                .iter()
                .rev()
                .find(|(range, _)| range.start < head)
                .or(self.diagnostics.last())
        };
        if let Some(at) = found.map(|(range, _)| range.start) {
            self.go_to(at..at, cx);
            self.hover(at, Duration::ZERO, cx);
        }
    }

    pub fn stage_change(&mut self, cx: &mut Context<Self>) {
        let range = self
            .buffer
            .selections
            .last()
            .copied()
            .unwrap_or(Selection::caret(self.head()))
            .range();
        let (first, last) = (
            self.buffer.line_of(range.start),
            self.buffer.line_of(range.end),
        );
        let now = self.buffer.rope.to_string();
        let mut chosen = self
            .base
            .as_ref()
            .map(|base| git::hunks(base, &now))
            .unwrap_or_default();
        chosen.retain(|hunk| {
            hunk.lines.start <= last && hunk.lines.end.max(hunk.lines.start + 1) > first
        });
        if !range.is_empty() {
            let whole = range.end > self.buffer.line_start(last);
            let wanted = first..last + whole as usize;
            chosen = chosen
                .iter()
                .map(|hunk| git::only_lines(hunk, &wanted))
                .collect();
        }
        let path = self
            .path
            .as_ref()
            .and_then(|path| self.git.read(cx).relative(path));
        let (Some(base), Some(path), false) = (self.base.clone(), path, chosen.is_empty()) else {
            return cx.emit(EditorEvent::Message(
                "There is no change to stage here".into(),
            ));
        };
        self.git.update(cx, |git, cx| {
            git.job(
                "Change staged",
                move |root| git::stage_changes(root, &path, &base, &now, &chosen),
                None,
                cx,
            )
        });
    }

    pub fn revert_change(&mut self, cx: &mut Context<Self>) {
        let line = self.buffer.line_of(self.head());
        let (Some(base), Some(hunk)) = (
            self.base.clone(),
            self.hunks
                .iter()
                .find(|hunk| hunk.lines.contains(&line) || hunk.lines.start == line),
        ) else {
            return;
        };
        let old: String = base
            .split_inclusive('\n')
            .skip(hunk.base.start)
            .take(hunk.base.len())
            .collect();
        let range =
            self.buffer.line_start(hunk.lines.start)..self.buffer.line_start(hunk.lines.end);
        self.change(
            vec![(range.clone(), old)],
            Some(vec![Selection::caret(range.start)]),
            false,
            cx,
        );
    }

    pub fn open_find(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_form && (replacing || self.preview().is_none()) {
            self.set_form(false, cx);
        }
        let seed = match self.preview() {
            Some(view) => view.read(cx).picked_text(),
            None => self.selected_text(),
        }
        .filter(|text| !text.contains('\n'));
        if self.find.is_none() {
            let query = cx.new(|cx| TextInput::new(cx).placeholder("Find").compact());
            let replacement = cx.new(|cx| TextInput::new(cx).placeholder("Replace").compact());
            let subscriptions = [
                cx.subscribe(&query, |this, _, event, cx| match event {
                    TextInputEvent::Changed => {
                        this.search(cx);
                        this.step_match(None, cx);
                    }
                    TextInputEvent::Submitted => this.step_match(Some(true), cx),
                }),
                cx.subscribe(&replacement, |this, _, event, cx| {
                    if *event == TextInputEvent::Submitted {
                        this.replace_match(false, cx);
                    }
                }),
            ];
            self.find = Some(FindBar {
                query,
                replacement,
                replacing,
                case: false,
                word: false,
                regex: false,
                matches: Vec::new(),
                invalid: false,
                _subscriptions: subscriptions,
            });
        }
        if let Some(find) = &mut self.find {
            find.replacing = replacing;
            find.query.update(cx, |input, cx| {
                if let Some(seed) = seed {
                    input.set_text(seed, cx);
                }
                input.focus(window);
            });
        }
        self.search(cx);
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.find.take().is_some();
        if open {
            self.search(cx);
            window.focus(&self.focus_handle(cx));
            cx.notify();
        }
        open
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        let preview = self.preview();
        let Some(find) = &mut self.find else {
            if let Some(view) = preview {
                view.update(cx, |view, cx| view.find(None, cx));
            }
            return;
        };
        let query = find.query.read(cx).text().to_string();
        let pattern = pattern(&query, find.case, find.word, find.regex);
        find.invalid = pattern.is_err();
        if let Some(view) = preview {
            let pattern = pattern.ok().filter(|_| !query.is_empty());
            view.update(cx, |view, cx| view.find(pattern, cx));
            return cx.notify();
        }
        find.matches = match pattern {
            Ok(pattern) if !query.is_empty() => pattern
                .find_iter(&self.buffer.rope.to_string())
                .map(|found| found.range())
                .filter(|range| !range.is_empty())
                .take(FIND_LIMIT)
                .collect(),
            _ => Vec::new(),
        };
        cx.notify();
    }

    pub fn step_match(&mut self, forward: Option<bool>, cx: &mut Context<Self>) {
        if let Some(view) = self.preview() {
            view.update(cx, |view, cx| view.step(forward, cx));
            return cx.notify();
        }
        let Some(find) = &self.find else {
            return;
        };
        let Some(current) = self
            .buffer
            .selections
            .last()
            .map(|selection| selection.range())
        else {
            return;
        };
        let matches = &find.matches;
        let found = match forward {
            Some(true) => matches
                .iter()
                .find(|range| range.start >= current.end && **range != current)
                .or(matches.first()),
            Some(false) => matches
                .iter()
                .rev()
                .find(|range| range.end <= current.start)
                .or(matches.last()),
            None => matches
                .iter()
                .find(|range| range.start >= current.start)
                .or(matches.first()),
        };
        if let Some(range) = found.cloned() {
            self.select(
                vec![Selection {
                    anchor: range.start,
                    head: range.end,
                }],
                Reveal::Center,
                cx,
            );
        }
    }

    pub fn replace_match(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(find) = &self.find else {
            return;
        };
        let text = find.replacement.read(cx).text().to_string();
        let current = self
            .buffer
            .selections
            .last()
            .map(|selection| selection.range());
        let Ok(pattern) = pattern(find.query.read(cx).text(), find.case, find.word, find.regex)
        else {
            return;
        };
        let expand = |range: &Range<usize>| {
            let old = self.buffer.slice(range.clone()).to_string();
            let new = if find.regex {
                pattern.replace(&old, text.as_str()).into_owned()
            } else {
                text.clone()
            };
            (range.clone(), new)
        };
        let edits: Vec<_> = find
            .matches
            .iter()
            .filter(|range| all || Some(*range) == current.as_ref())
            .map(expand)
            .collect();
        let after = all.then(|| {
            vec![Selection::caret(
                edits.first().map_or(0, |(range, _)| range.start),
            )]
        });
        self.change(edits, after, false, cx);
        if !all {
            self.step_match(Some(true), cx);
        }
    }

    pub fn document(&self) -> Value {
        json!({ "uri": self.path.as_deref().map(lsp::uri) })
    }

    pub fn position_params(&self, at: usize) -> Value {
        json!({ "textDocument": self.document(), "position": self.buffer.lsp_position(at) })
    }

    pub fn ask(
        &self,
        capability: &str,
        method: &str,
        params: Value,
        cx: &App,
    ) -> Vec<(
        lsp::Provider,
        impl Future<Output = Result<Value, String>> + use<>,
    )> {
        match (&self.lsp, &self.path) {
            (Some(lsp), Some(path)) => lsp::request(path, lsp, capability, method, params, cx),
            _ => Vec::new(),
        }
    }

    pub fn complete(&mut self, trigger: Option<String>, cx: &mut Context<Self>) {
        let head = self.head();
        if let Some((start, all)) = self.suggest_settings().filter(|(_, all)| !all.is_empty()) {
            self.completion = Some(Completion {
                items: Vec::new(),
                all,
                selected: 0,
                start,
                scroll: Default::default(),
            });
            return self.filter_completion(cx);
        }
        let start = self.buffer.word_at(head).start;
        let mut params = self.position_params(head);
        params["context"] = match &trigger {
            Some(character) => json!({ "triggerKind": 2, "triggerCharacter": character }),
            None => json!({ "triggerKind": 1 }),
        };
        let requests = self.ask("completionProvider", "textDocument/completion", params, cx);
        let rope = (trigger.is_none() && self.buffer.len() < SYNC_PARSE_LIMIT * 10)
            .then(|| self.buffer.rope.clone());
        self.completion_task = Some(cx.spawn(async move |this, cx| {
            let mut all = Vec::new();
            let (providers, replies): (Vec<_>, Vec<_>) = requests.into_iter().unzip();
            for (provider, reply) in providers
                .into_iter()
                .zip(futures::future::join_all(replies).await)
            {
                let Ok(reply) = reply else { continue };
                let items = reply
                    .as_array()
                    .or(reply["items"].as_array())
                    .cloned()
                    .unwrap_or_default();
                all.extend(items.into_iter().map(|item| (item, Some(provider.clone()))));
            }
            if all.is_empty()
                && let Some(rope) = rope
            {
                let words = cx
                    .background_executor()
                    .spawn(async move { words(&rope, start..head) })
                    .await;
                all.extend(
                    words
                        .into_iter()
                        .map(|word| (json!({ "label": word, "kind": 1 }), None)),
                );
            }
            this.update(cx, |this, cx| {
                this.completion = Some(Completion {
                    items: Vec::new(),
                    all,
                    selected: 0,
                    start,
                    scroll: Default::default(),
                });
                this.filter_completion(cx);
            })
            .ok();
        }));
    }

    fn filter_completion(&mut self, cx: &mut Context<Self>) {
        if self.vim_mode().is_some_and(|mode| !mode.is_insert()) {
            self.completion = None;
            return;
        }
        let head = self.head();
        let Some(completion) = &mut self.completion else {
            return;
        };
        if head < completion.start
            || self.buffer.line_of(head) != self.buffer.line_of(completion.start)
        {
            self.completion = None;
            return;
        }
        let query = self.buffer.slice(completion.start..head).to_string();
        let mut scored: Vec<_> = completion
            .all
            .iter()
            .enumerate()
            .filter_map(|(ix, (item, _))| {
                let label = item["label"].as_str()?;
                let (score, hits) = match item["filterText"].as_str().filter(|text| *text != label)
                {
                    Some(text) => (
                        fuzzy::score(&query, text)
                            .or_else(|| fuzzy::score(&query, label))?
                            .0,
                        Vec::new(),
                    ),
                    None => fuzzy::score(&query, label)?,
                };
                let exact = label.starts_with(&query) as i32 * 40;
                let preselect = item["preselect"].as_bool().unwrap_or(false) as i32 * 20;
                Some((
                    -(score + exact + preselect),
                    item["sortText"].as_str().unwrap_or(label),
                    ix,
                    hits,
                ))
            })
            .collect();
        scored.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        let only = scored.len() == 1 && completion.all[scored[0].2].0["label"] == query.as_str();
        completion.items = scored
            .into_iter()
            .take(300)
            .map(|(_, _, ix, hits)| (ix, hits))
            .collect();
        completion.selected = 0;
        completion
            .scroll
            .scroll_to_item(0, gpui::ScrollStrategy::Top);
        if completion.items.is_empty() || only {
            self.completion = None;
        }
        cx.notify();
    }

    pub fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        self.completion_task = None;
        let Some((item, provider)) = completion
            .items
            .get(completion.selected)
            .map(|(ix, _)| &completion.all[*ix])
        else {
            return false;
        };
        let head = self.head();
        if let Some(kind) = item["editar"].as_str() {
            let text = self.buffer.rope.to_string();
            let start = if text[..completion.start].ends_with('"') {
                completion.start - 1
            } else {
                completion.start
            };
            let tail = text[head..].find(['"', '\n', ',', ':']).unwrap_or(0);
            let end = if text[head + tail..].starts_with('"') && start < completion.start {
                head + tail + 1
            } else {
                head
            };
            let next = text[end..].trim_start();
            let mut written = if kind == "key" {
                item["label"].to_string()
            } else {
                item["value"].as_str().unwrap_or_default().to_string()
            };
            let mut chosen = written.len()..written.len();
            if kind == "key" && !next.starts_with(':') {
                let line = self.buffer.line(self.buffer.line_of(start));
                let lead: String = line
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let value = item["value"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\n', &format!("\n{lead}"))
                    .replace('\t', &self.buffer.indent);
                let (value, stop) = lsp::snippet(&value);
                let base = written.len() + 2;
                chosen = stop.map_or(base + value.len()..base + value.len(), |stop| {
                    base + stop.start..base + stop.end
                });
                written = format!("{written}: {value}");
                if next.starts_with('"') {
                    written.push(',');
                }
            }
            let after = Selection {
                anchor: start + chosen.start,
                head: start + chosen.end,
            };
            self.change(vec![(start..end, written)], Some(vec![after]), false, cx);
            return true;
        }
        let edit = &item["textEdit"];
        let source = edit["newText"]
            .as_str()
            .or(item["insertText"].as_str())
            .or(item["label"].as_str())
            .unwrap_or_default();
        let range = match edit.get("range") {
            Some(range) => self.buffer.lsp_range(range).start.min(head)..head,
            None => completion.start..head,
        };
        let (text, stop) = if item["insertTextFormat"].as_u64() == Some(2) {
            lsp::snippet(source)
        } else {
            (source.to_string(), None)
        };
        let line = self.buffer.line(self.buffer.line_of(range.start));
        let lead: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let reindent = |text: &str| {
            text.replace('\n', &format!("\n{lead}"))
                .replace('\t', &self.buffer.indent)
        };
        let stop =
            stop.map(|stop| reindent(&text[..stop.start]).len()..reindent(&text[..stop.end]).len());
        let text = reindent(&text);
        let length = range.len();
        let same = self
            .buffer
            .selections
            .iter()
            .all(|selection| selection.is_empty() && selection.head >= length);
        let carets: Vec<_> = if same {
            self.buffer
                .selections
                .iter()
                .map(|selection| selection.head)
                .collect()
        } else {
            vec![head]
        };
        let mut after = Vec::new();
        for (ix, caret) in carets.iter().enumerate() {
            let start = caret - length + ix * text.len() - ix * length;
            let stop = stop.clone().unwrap_or(text.len()..text.len());
            after.push(Selection {
                anchor: start + stop.start,
                head: start + stop.end,
            });
        }
        let edits = carets
            .iter()
            .map(|caret| (caret - length..*caret, text.clone()))
            .collect();
        self.change(edits, Some(after), false, cx);
        let provider = provider.clone();
        match item["additionalTextEdits"].as_array() {
            Some(extra) => self.apply_edits(&extra.clone(), cx),
            None => {
                if let Some((_, rpc)) = provider {
                    let resolved = rpc.request("completionItem/resolve", item.clone());
                    let version = self.buffer.version;
                    cx.spawn(async move |this, cx| {
                        if let Ok(item) = resolved.await {
                            this.update(cx, |this, cx| {
                                if this.buffer.version == version
                                    && let Some(extra) = item["additionalTextEdits"].as_array()
                                {
                                    this.apply_edits(extra, cx);
                                }
                            })
                            .ok();
                        }
                    })
                    .detach();
                }
            }
        }
        true
    }

    pub fn patch(&mut self, range: Range<usize>, text: String, cx: &mut Context<Self>) {
        let reveal = self.reveal.take();
        self.edit_lines(vec![(range, text)], cx);
        self.reveal = reveal;
    }

    pub fn apply_edits(&mut self, edits: &[Value], cx: &mut Context<Self>) {
        let edits: Vec<_> = edits
            .iter()
            .filter_map(|edit| {
                Some((
                    self.buffer.lsp_range(&edit["range"]),
                    edit["newText"].as_str()?.replace("\r\n", "\n"),
                ))
            })
            .collect();
        if let [(range, text)] = edits.as_slice()
            && range.start == 0
            && range.end == self.buffer.len()
        {
            self.buffer.replace_all(text);
            self.edited(cx);
        } else {
            let mut edits = edits;
            edits.sort_by_key(|(range, _)| range.start);
            self.edit_lines(edits, cx);
        }
    }

    pub fn hover(&mut self, at: usize, delay: Duration, cx: &mut Context<Self>) {
        let problems: Vec<String> = self
            .diagnostics
            .iter()
            .filter(|(range, _)| range.start <= at && at <= range.end)
            .map(|(_, item)| format!("**{}**: {}", item.source, item.message))
            .collect();
        let line = self.buffer.line_of(at) + 1;
        let problem = (!problems.is_empty()).then(|| (problems.join("\n").replace("**", ""), line));
        let near: Vec<_> = self
            .diagnostics
            .iter()
            .filter(|(range, _)| range.start <= at && at <= range.end)
            .collect();
        let spot = near
            .first()
            .map(|(range, _)| range.clone())
            .unwrap_or(at..at);
        let raw: Vec<_> = near.into_iter().map(|(_, item)| item.raw.clone()).collect();
        let fixes = if problem.is_some() && !self.readonly {
            let place = json!({ "start": self.buffer.lsp_position(spot.start), "end": self.buffer.lsp_position(spot.end) });
            self.ask("codeActionProvider", "textDocument/codeAction", json!({ "textDocument": self.document(), "range": place, "context": { "diagnostics": raw, "triggerKind": 1, "only": ["quickfix"] } }), cx)
        } else {
            Vec::new()
        };
        let word = self.buffer.word_at(at);
        let value = self
            .debugger
            .as_ref()
            .filter(|_| !word.is_empty())
            .and_then(|debugger| {
                let start = self.buffer.line_start(line - 1);
                let before = self.buffer.slice(start..word.end).to_string();
                let from = before
                    .rfind(|c: char| !c.is_alphanumeric() && !"_$.".contains(c))
                    .map_or(0, |at| {
                        at + before[at..].chars().next().map_or(1, char::len_utf8)
                    });
                debugger.read(cx).peek(before[from..].to_string())
            });
        let requests = if word.is_empty() {
            Vec::new()
        } else {
            self.ask(
                "hoverProvider",
                "textDocument/hover",
                self.position_params(at),
                cx,
            )
        };
        if requests.is_empty() && problems.is_empty() && value.is_none() {
            return;
        }
        self.popup_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let mut parts = problems;
            if let Some(value) = value {
                parts.extend(value.await);
            }
            for (_, reply) in requests {
                let text = reply
                    .await
                    .map(|reply| hover_text(&reply["contents"]))
                    .unwrap_or_default();
                if !text.trim().is_empty() {
                    parts.push(text);
                }
            }
            this.update(cx, |this, cx| {
                this.popup = (!parts.is_empty()).then(|| Popup {
                    at: if word.is_empty() { at } else { word.start },
                    segments: markdown::segments(&parts.join("\n\n")),
                    signature: false,
                    problem: problem.clone(),
                    fixes: Vec::new(),
                    bounds: Default::default(),
                });
                cx.notify();
            })
            .ok();
            let mut found = Vec::new();
            for ((_, rpc), reply) in fixes {
                let items = reply
                    .await
                    .ok()
                    .and_then(|reply| reply.as_array().cloned())
                    .unwrap_or_default();
                found.extend(
                    items
                        .into_iter()
                        .filter(|item| item["disabled"].is_null())
                        .filter_map(|item| {
                            Some((
                                item["title"].as_str()?.to_string().into(),
                                item,
                                rpc.clone(),
                            ))
                        }),
                );
            }
            found.truncate(6);
            this.update(cx, |this, cx| {
                if let Some(popup) = this
                    .popup
                    .as_mut()
                    .filter(|popup| popup.problem.is_some() && popup.problem == problem)
                {
                    popup.fixes = found;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn leave_hover(&mut self, mouse: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.as_ref().filter(|popup| !popup.signature) else {
            return self.hide_hover(cx);
        };
        let bounds = popup.bounds.get();
        let away =
            |at: Pixels, from: Pixels, to: Pixels| (from - at).max(at - to).max(gpui::px(0.));
        let distance = away(mouse.x, bounds.left(), bounds.right())
            + away(mouse.y, bounds.top(), bounds.bottom());
        if self
            .leaving
            .as_ref()
            .is_some_and(|(last, _)| distance >= *last)
        {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE_DELAY).await;
            this.update(cx, |this, cx| {
                this.leaving = None;
                this.hide_hover(cx);
                if let Some(at) = this.hovering.filter(|_| settings::flag("hover_info", cx)) {
                    this.hover(at, Duration::ZERO, cx);
                }
            })
            .ok();
        });
        self.leaving = Some((distance, task));
    }

    pub fn hide_hover(&mut self, cx: &mut Context<Self>) {
        if self.popup.as_ref().is_none_or(|popup| !popup.signature) {
            self.popup_task = None;
            if self.popup.take().is_some() {
                cx.notify();
            }
        }
    }

    pub fn signature(&mut self, cx: &mut Context<Self>) {
        let at = self.head();
        let requests = self.ask(
            "signatureHelpProvider",
            "textDocument/signatureHelp",
            self.position_params(at),
            cx,
        );
        self.popup_task = Some(cx.spawn(async move |this, cx| {
            let mut found = None;
            for (_, reply) in requests {
                found = found.or(reply.await.ok().and_then(|reply| signature_text(&reply)));
            }
            this.update(cx, |this, cx| {
                this.popup = found.map(|text| Popup {
                    at,
                    segments: markdown::segments(&text),
                    signature: true,
                    problem: None,
                    fixes: Vec::new(),
                    bounds: Default::default(),
                });
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn locate(&mut self, references: bool, at: usize, cx: &mut Context<Self>) {
        self.locate_kind(
            if references {
                "references"
            } else {
                "definition"
            },
            at,
            false,
            cx,
        );
    }

    pub fn peek(&mut self, kind: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.results.is_some() {
            cx.propagate();
        } else if !self.leave_peek(false, window, cx) {
            self.locate_kind(kind, self.head(), true, cx);
        }
    }

    pub fn locate_kind(
        &mut self,
        kind: &'static str,
        at: usize,
        peek: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, range)) = self.place_of(at) {
            return cx.emit(EditorEvent::Open(path, Some(range)));
        }
        let references = kind == "references";
        let mut params = self.position_params(at);
        let (capability, method) = if references {
            params["context"] = json!({ "includeDeclaration": true });
            ("referencesProvider", "textDocument/references")
        } else {
            match kind {
                "implementation" => ("implementationProvider", "textDocument/implementation"),
                "type definition" => ("typeDefinitionProvider", "textDocument/typeDefinition"),
                _ => ("definitionProvider", "textDocument/definition"),
            }
        };
        let requests = self.ask(capability, method, params, cx);
        let origins = if references {
            let (capability, method) = ("definitionProvider", "textDocument/definition");
            self.ask(capability, method, self.position_params(at), cx)
        } else {
            Vec::new()
        };
        let word = self.buffer.slice(self.buffer.word_at(at)).to_string();
        let lsp = self.lsp.as_ref();
        let missing = lsp.and_then(|lsp| lsp.read(cx).missing(self.buffer.lang));
        cx.spawn(async move |this, cx| {
            let mut answers = [Vec::new(), Vec::new()];
            for (all, requests) in answers.iter_mut().zip([requests, origins]) {
                for (_, reply) in requests {
                    match reply.await {
                        Ok(Value::Array(items)) => all.extend(items),
                        Ok(item @ Value::Object(_)) => all.push(item),
                        _ => {}
                    }
                }
            }
            let [found, defined] = answers;
            this.update(cx, |_, cx| {
                if found.is_empty() {
                    cx.emit(EditorEvent::Message(match missing {
                        Some(def) => {
                            format!("To find this, install {} from the status bar", def.name)
                        }
                        None => format!("No {kind} found for “{word}”"),
                    }));
                } else if peek {
                    let to = if references { "to" } else { "of" };
                    let title = format!("{}{} {to} {word}", kind[..1].to_uppercase(), &kind[1..]);
                    cx.emit(EditorEvent::Peek { title, at, found });
                } else if found.len() == 1 && !references {
                    if let Some((path, range)) = location(&found[0]) {
                        cx.emit(EditorEvent::Open(path, Some(range)));
                    }
                } else {
                    let title = match kind {
                        "references" => "References to",
                        "implementation" => "Implementations of",
                        "type definition" => "Types of",
                        _ => "Definitions of",
                    };
                    cx.emit(EditorEvent::Locations {
                        title: title.into(),
                        word,
                        found,
                        defined,
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn start_rename(&mut self, cx: &mut Context<Self>) {
        let word = self.buffer.word_at(self.head());
        if !word.is_empty() {
            cx.emit(EditorEvent::Rename(self.buffer.slice(word).to_string()));
        }
    }

    pub fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut params = self.position_params(self.head());
        params["newName"] = json!(name);
        let requests = self.ask("renameProvider", "textDocument/rename", params, cx);
        cx.spawn(async move |this, cx| {
            let mut issue = "No language server here can rename this symbol".to_string();
            for (_, reply) in requests {
                match reply.await {
                    Ok(edit) if edit.is_object() => {
                        this.update(cx, |_, cx| cx.emit(EditorEvent::Edit(edit)))
                            .ok();
                        return;
                    }
                    Ok(_) => {}
                    Err(error) => issue = error,
                }
            }
            this.update(cx, |_, cx| cx.emit(EditorEvent::Message(issue)))
                .ok();
        })
        .detach();
    }

    pub fn code_actions(&mut self, cx: &mut Context<Self>) {
        let range = self
            .buffer
            .selections
            .last()
            .map_or(0..0, |selection| selection.range());
        let near: Vec<_> = self
            .diagnostics
            .iter()
            .filter(|(span, _)| span.start <= range.end && range.start <= span.end)
            .map(|(_, item)| item.raw.clone())
            .collect();
        let params = json!({
            "textDocument": self.document(),
            "range": { "start": self.buffer.lsp_position(range.start), "end": self.buffer.lsp_position(range.end) },
            "context": { "diagnostics": near, "triggerKind": 1 },
        });
        let requests = self.ask("codeActionProvider", "textDocument/codeAction", params, cx);
        cx.spawn(async move |this, cx| {
            let mut found = Vec::new();
            for (provider, reply) in requests {
                if let Ok(Value::Array(items)) = reply.await {
                    found.extend(
                        items
                            .into_iter()
                            .filter(|item| item["disabled"].is_null())
                            .map(|item| {
                                (
                                    item["title"].as_str().unwrap_or_default().to_string(),
                                    item,
                                    provider.clone(),
                                )
                            }),
                    );
                }
            }
            this.update(cx, |_, cx| {
                cx.emit(if found.is_empty() {
                    EditorEvent::Message("No code actions available here".into())
                } else {
                    EditorEvent::Actions(found)
                })
            })
            .ok();
        })
        .detach();
    }

    fn format_with(
        &mut self,
        tool: &'static tools::Tool,
        root: &Path,
        path: &Path,
        then_save: bool,
        cx: &mut Context<Self>,
    ) {
        let job = tools::Job::new(
            tool,
            root,
            path,
            self.buffer.rope.to_string(),
            &self.buffer.indent,
            cx,
        );
        let version = self.buffer.version;
        let work = cx.background_spawn(async move { job.format() });
        let limit = cx.background_executor().timer(Duration::from_secs(20));
        cx.spawn(async move |this, cx| {
            let outcome = match futures::future::select(work, limit).await {
                futures::future::Either::Left((outcome, _)) => outcome,
                _ => Err(format!("{} took too long", tool.title)),
            };
            this.update(cx, |this, cx| {
                match outcome {
                    Ok(text) if this.buffer.version == version => {
                        if this.buffer.rope != text.replace("\r\n", "\n").as_str() {
                            this.buffer.replace_all(&text);
                            this.edited(cx);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => cx.emit(EditorEvent::Message(error)),
                }
                if then_save {
                    this.write(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn offers(&self, capability: &str, cx: &App) -> bool {
        self.lsp
            .as_ref()
            .zip(self.path.as_ref())
            .is_some_and(|(lsp, path)| !lsp.read(cx).providers(path, capability).is_empty())
    }

    pub fn on_change(&self) -> bool {
        let line = self.buffer.line_of(self.head());
        self.hunks
            .iter()
            .any(|hunk| hunk.lines.contains(&line) || hunk.lines.start == line)
    }

    pub fn formatters(&self, cx: &App) -> Vec<(SharedString, String, bool)> {
        let Some((lsp, path)) = self.lsp.as_ref().zip(self.path.as_ref()) else {
            return Vec::new();
        };
        let lsp = lsp.read(cx);
        let chosen = tools::chosen(Some(&lsp.root), self.buffer.lang.id, cx);
        let ready = tools::TOOLS.iter().filter(|tool| {
            !tool.lint
                && tool.languages.contains(&self.buffer.lang.id)
                && tool.is_ready_for(&lsp.root, path)
        });
        let mut out: Vec<_> = ready
            .map(|tool| {
                (
                    tool.title.into(),
                    tool.name.to_string(),
                    chosen.iter().any(|name| name == tool.name),
                )
            })
            .collect();
        for (name, _) in lsp.providers(path, "documentFormattingProvider") {
            let id = crate::language::lsp::registry_name(&name).to_string();
            let picked = chosen.contains(&id);
            out.push((name, id, picked));
        }
        if !out.iter().any(|one| one.2)
            && let Some(first) = out.iter_mut().find(|one| tools::named(&one.1).is_none())
        {
            first.2 = true;
        }
        out.sort_by_key(|one| !one.2);
        out
    }

    pub fn prefer(&self, name: &str, cx: &mut App) {
        let lang = self.buffer.lang.id;
        let mut all = settings::get("tools", cx);
        for (_, languages) in all
            .as_object_mut()
            .into_iter()
            .flatten()
            .filter(|(name, _)| tools::named(name).is_none_or(|tool| !tool.lint))
        {
            if let Some(languages) = languages.as_array_mut() {
                languages.retain(|one| one != lang);
            }
        }
        let mut languages = all[name].as_array().cloned().unwrap_or_default();
        languages.push(json!(lang));
        all[name] = json!(languages);
        settings::set("tools", all, cx);
    }

    pub fn format(&mut self, then_save: bool, cx: &mut Context<Self>) {
        self.format_by(None, then_save, cx)
    }

    pub fn format_by(&mut self, wanted: Option<String>, then_save: bool, cx: &mut Context<Self>) {
        let root = self.lsp.as_ref().map(|lsp| lsp.read(cx).root.clone());
        let chosen = wanted
            .map(|name| vec![name])
            .unwrap_or_else(|| tools::chosen(root.as_deref(), self.buffer.lang.id, cx));
        let tool = chosen
            .iter()
            .filter_map(|name| tools::named(name))
            .find(|tool| !tool.lint);
        if let (Some(tool), Some(path)) = (tool, self.path.clone()) {
            let root = root.filter(|root| path.starts_with(root)).map_or_else(
                || path.parent().unwrap_or(&path).to_path_buf(),
                |root| root.to_path_buf(),
            );
            self.format_with(tool, &root, &path, then_save, cx);
            return;
        }
        let options = json!({ "tabSize": self.buffer.indent.len().max(4), "insertSpaces": self.buffer.indent != "\t" });
        let options = if self.buffer.indent == "  " {
            json!({ "tabSize": 2, "insertSpaces": true })
        } else {
            options
        };
        let params = json!({ "textDocument": self.document(), "options": options });
        let mut requests = self.ask(
            "documentFormattingProvider",
            "textDocument/formatting",
            params,
            cx,
        );
        if requests.is_empty() && !then_save {
            let ready = self.formatters(cx);
            match ready.as_slice() {
                [(_, name, _)] => return self.format_by(Some(name.clone()), false, cx),
                [_, _, ..] => return cx.emit(EditorEvent::Formatters),
                _ => {}
            }
        }
        requests.sort_by_key(|((name, _), _)| {
            !chosen
                .iter()
                .any(|one| one == crate::language::lsp::registry_name(name))
        });
        let version = self.buffer.version;
        let name = self.buffer.lang.name;
        cx.spawn(async move |this, cx| {
            let mut edits = None;
            for (_, reply) in requests {
                if let Ok(Value::Array(items)) = reply.await {
                    edits = Some(items);
                    break;
                }
            }
            this.update(cx, |this, cx| {
                match edits {
                    Some(edits) if this.buffer.version == version => this.apply_edits(&edits, cx),
                    None if !then_save => cx.emit(EditorEvent::Message(format!(
                        "No formatter is running for {name}"
                    ))),
                    _ => {}
                }
                if then_save {
                    this.write(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn format_selection(&mut self, cx: &mut Context<Self>) {
        let range = self.buffer.selections.last().map(|one| one.range());
        let Some(range) = range.filter(|range| !range.is_empty()) else {
            return self.format(false, cx);
        };
        let spaces = self.buffer.indent != "\t";
        let size = if spaces { self.buffer.indent.len() } else { 4 };
        let params = json!({
            "textDocument": self.document(),
            "range": { "start": self.buffer.lsp_position(range.start), "end": self.buffer.lsp_position(range.end) },
            "options": { "tabSize": size, "insertSpaces": spaces },
        });
        let capability = "documentRangeFormattingProvider";
        let requests = self.ask(capability, "textDocument/rangeFormatting", params, cx);
        let version = self.buffer.version;
        cx.spawn(async move |this, cx| {
            let mut edits = None;
            for (_, reply) in requests {
                if let Ok(Value::Array(items)) = reply.await {
                    edits = Some(items);
                    break;
                }
            }
            this.update(cx, |this, cx| match edits {
                Some(edits) if this.buffer.version == version => this.apply_edits(&edits, cx),
                Some(_) => {}
                None => cx.emit(EditorEvent::Message(
                    "The language server of this file can only format all of it".into(),
                )),
            })
            .ok();
        })
        .detach();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.tidy(cx);
        if settings::for_lang("format_on_save", self.buffer.lang.id, cx) == json!(true)
            && self.buffer.is_dirty()
        {
            self.format(true, cx);
        } else {
            self.write(cx);
        }
    }

    pub fn go_to_byte(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.select(
            vec![Selection::caret(self.buffer.clip(at))],
            Reveal::Center,
            cx,
        );
    }

    pub fn is_form(&self) -> bool {
        self.show_form && self.form.is_some()
    }

    fn tidy(&mut self, cx: &mut Context<Self>) {
        let mut edits = Vec::new();
        let style = self.style(cx);
        self.buffer.crlf = style.crlf.unwrap_or(self.buffer.crlf);
        if style
            .trim
            .unwrap_or(settings::for_lang("trim_on_save", self.buffer.lang.id, cx) == json!(true))
        {
            for line in 0..self.buffer.line_count() {
                let (start, end) = (self.buffer.line_start(line), self.buffer.line_end(line));
                let text = self.buffer.slice(start..end).to_string();
                let kept = text.trim_end_matches([' ', '\t']).len();
                if kept < text.len() {
                    edits.push((start + kept..end, String::new()));
                }
            }
        }
        let end = self.buffer.len();
        if style
            .newline
            .unwrap_or(settings::for_lang("final_newline", self.buffer.lang.id, cx) == json!(true))
            && end > 0
            && self.buffer.slice(end - 1..end) != "\n"
        {
            match edits.last_mut() {
                Some((range, text)) if range.end == end => text.push('\n'),
                _ => edits.push((end..end, "\n".into())),
            }
        }
        if !edits.is_empty() {
            let carets = self
                .buffer
                .selections
                .iter()
                .map(|selection| selection.head)
                .collect::<Vec<_>>();
            let moved = |at: usize| {
                let removed: usize = edits
                    .iter()
                    .map(|(range, _)| at.clamp(range.start, range.end) - range.start)
                    .sum();
                Selection::caret(at - removed)
            };
            let after = carets.into_iter().map(moved).collect();
            self.change(edits, Some(after), false, cx);
        }
    }

    pub fn autosave(&mut self, cx: &mut Context<Self>) {
        if self.path.is_some() && self.buffer.is_dirty() && !self.changed_on_disk() {
            self.saved_alone = true;
            self.write(cx);
        }
    }

    pub fn write(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let text = self.buffer.disk_text();
        if let Err(error) = std::fs::write(&path, &text) {
            cx.emit(EditorEvent::Message(format!(
                "{} could not be saved: {error}",
                self.title
            )));
            return;
        }
        crate::workspace::history::keep(
            &path,
            self.disk.as_deref().map(str::to_string),
            text.clone(),
            cx,
        );
        self.disk = Some(text.into());
        self.buffer.mark_saved();
        if let Some(lsp) = &self.lsp {
            lsp.update(cx, |lsp, cx| lsp.saved(&path, cx));
        }
        cx.emit(EditorEvent::Saved);
        cx.notify();
    }

    pub fn copy_from(&mut self, source: &Entity<Editor>, cx: &mut Context<Self>) {
        let source = source.read(cx);
        let mut buffer = Buffer::new(&source.buffer.disk_text(), source.buffer.lang);
        buffer.indent = source.buffer.indent.clone();
        buffer.selections = source.buffer.selections.clone();
        buffer.version = source.buffer.version;
        if source.buffer.is_dirty() {
            buffer.mark_changed();
        }
        let source_conflicts = source.conflicts.clone();
        let (disk, form, scroll) = (source.disk.clone(), source.show_form, source.scroll);
        (self.buffer, self.disk, self.show_form, self.scroll) = (buffer, disk, form, scroll);
        self.conflicts = source_conflicts;
        self.parse(cx);
        self.load_diagnostics(cx);
        self.load_base(cx);
    }

    pub fn mirror(&mut self, source: &Entity<Editor>, cx: &mut Context<Self>) {
        let source = source.read(cx);
        let (rope, dirty) = (source.buffer.rope.clone(), source.buffer.is_dirty());
        let (disk, version) = (source.disk.clone(), source.buffer.version);
        self.disk = disk;
        if self.buffer.rope != rope {
            self.buffer.become_like(&rope);
            self.buffer.version = version;
            self.buffer.lsp_changes.clear();
            self.buffer.refresh_folds();
            self.find_conflicts();
            self.parse(cx);
            self.goals.clear();
            self.diff(Duration::from_millis(150), cx);
            self.search(cx);
            cx.emit(EditorEvent::Mirrored);
        }
        if !dirty {
            self.buffer.mark_saved();
        }
        cx.notify();
    }

    pub fn unsaved(&self) -> bool {
        self.buffer.is_dirty() && (self.path.is_some() || self.buffer.rope.len_bytes() > 0)
    }

    pub fn changed_on_disk(&self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        std::fs::read_to_string(path).is_ok_and(|text| self.disk.as_deref() != Some(&text))
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self
            .path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
        else {
            return;
        };
        if self.disk.as_deref() == Some(&text) || self.buffer.is_dirty() {
            return;
        }
        if let Some(path) = &self.path {
            crate::workspace::history::keep(
                path,
                self.disk.as_deref().map(str::to_string),
                text.clone(),
                cx,
            );
        }
        self.buffer.replace_all(&text);
        self.conflicts = conflicts::find(&text);
        self.disk = Some(text.into());
        self.buffer.mark_saved();
        self.edited(cx);
    }

    fn utf16(&self, at: usize) -> usize {
        self.buffer
            .rope
            .char_to_utf16_cu(self.buffer.rope.byte_to_char(at))
    }

    fn from_utf16(&self, at: usize) -> usize {
        let rope = &self.buffer.rope;
        rope.char_to_byte(rope.utf16_cu_to_char(at.min(rope.len_utf16_cu())))
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.from_utf16(range.start);
        let span = start..self.from_utf16(range.end).max(start);
        actual.replace(self.utf16(span.start)..self.utf16(span.end));
        Some(self.buffer.slice(span).to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.buffer.selections.last()?;
        let range = selection.range();
        Some(UTF16Selection {
            range: self.utf16(range.start)..self.utf16(range.end),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|range| self.utf16(range.start)..self.utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.vim_mode() {
            Some(crate::vim::Mode::Replace) => {
                let vim = self.vim.as_mut();
                if let Some(range) = vim.and_then(|vim| vim.replace_char(&self.buffer)) {
                    return self.change(vec![(range, text.to_string())], None, true, cx);
                }
            }
            Some(mode) if !mode.is_insert() => {
                self.marked = None;
                for c in text.chars() {
                    self.vim_feed(
                        if c == ' ' {
                            "<Space>".into()
                        } else {
                            c.to_string()
                        }
                        .as_str(),
                        window,
                        cx,
                    );
                }
                return;
            }
            _ => {}
        }
        let target = range
            .map(|range| self.from_utf16(range.start)..self.from_utf16(range.end))
            .or(self.marked.take());
        if let Some(range) = target {
            self.buffer.selections = vec![Selection {
                anchor: range.start,
                head: range.end,
            }];
            self.each(true, cx, |_, selection| {
                (selection.range(), text.to_string())
            });
        } else if !text.is_empty() {
            self.insert(text, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|range| self.from_utf16(range.start)..self.from_utf16(range.end))
            .or(self.marked.take())
            .unwrap_or_else(|| {
                self.buffer
                    .selections
                    .last()
                    .map_or(0..0, |selection| selection.range())
            });
        let byte = |utf16: usize| {
            let mut left = utf16;
            text.char_indices()
                .find(|(_, c)| {
                    let done = left == 0;
                    left = left.saturating_sub(c.len_utf16());
                    done
                })
                .map_or(text.len(), |(ix, _)| ix)
        };
        let caret = selected.map_or(text.len(), |selected| byte(selected.end));
        let start = range.start;
        self.change(
            vec![(range, text.to_string())],
            Some(vec![Selection::caret(start + caret)]),
            true,
            cx,
        );
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.from_utf16(range.start);
        let layout = self.layout.as_ref()?;
        Some(Bounds::new(
            layout.point(&self.buffer, at)?,
            gpui::size(px(2.), layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.layout.as_ref()?.offset(&self.buffer, point);
        Some(self.utf16(at))
    }
}

pub fn pattern(query: &str, case: bool, word: bool, regex: bool) -> Result<Regex, regex::Error> {
    let source = if regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let source = if word {
        format!(r"\b(?:{source})\b")
    } else {
        source
    };
    RegexBuilder::new(&source)
        .case_insensitive(!case)
        .multi_line(true)
        .build()
}

fn words(rope: &Rope, skip: Range<usize>) -> Vec<String> {
    let text = rope.to_string();
    let mut seen = std::collections::BTreeSet::new();
    let mut at = 0;
    for word in text.split(|c: char| !is_word(c)) {
        let start = at;
        at += word.len();
        at += text[at..].chars().next().map_or(0, char::len_utf8);
        if word.len() > 2 && start != skip.start && !word.starts_with(|c: char| c.is_ascii_digit())
        {
            seen.insert(word);
        }
    }
    seen.into_iter().map(str::to_string).collect()
}

fn hover_text(contents: &Value) -> String {
    match contents {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(hover_text)
            .collect::<Vec<_>>()
            .join("\n\n"),
        Value::Object(item) => {
            let text = item
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match item.get("language").and_then(Value::as_str) {
                Some(language) => format!("```{language}\n{text}\n```"),
                None => text.to_string(),
            }
        }
        _ => String::new(),
    }
}

fn signature_text(reply: &Value) -> Option<String> {
    let active = reply["activeSignature"].as_u64().unwrap_or(0) as usize;
    let signature = reply["signatures"].get(active)?;
    let label = signature["label"].as_str()?;
    let parameter = reply["activeParameter"]
        .as_u64()
        .or(signature["activeParameter"].as_u64())
        .unwrap_or(0) as usize;
    let highlighted = match &signature["parameters"][parameter]["label"] {
        Value::String(name) => label.replacen(name.as_str(), &format!("**{name}**"), 1),
        Value::Array(range) => {
            let units: Vec<u16> = label.encode_utf16().collect();
            let at = |ix: usize| (range[ix].as_u64().unwrap_or(0) as usize).min(units.len());
            let (start, end) = (at(0), at(1).max(at(0)));
            let part = |range: Range<usize>| String::from_utf16_lossy(&units[range]);
            format!(
                "{}**{}**{}",
                part(0..start),
                part(start..end),
                part(end..units.len())
            )
        }
        _ => label.to_string(),
    };
    Some(highlighted)
}

pub fn location(value: &Value) -> Option<(PathBuf, Value)> {
    let uri = value["uri"].as_str().or(value["targetUri"].as_str())?;
    let range = value.get("range").or(value.get("targetSelectionRange"))?;
    Some((lsp::from_uri(uri)?, range.clone()))
}
