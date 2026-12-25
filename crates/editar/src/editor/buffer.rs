use std::{
    ops::Range,
    time::{Duration, Instant},
};

use ropey::{Rope, RopeSlice};
use serde_json::{Value, json};
use tree_sitter::InputEdit;

use crate::{
    editor::folds::Hidden,
    editor::syntax::{self, Kind, Lang, Syntax},
    language::extras::Hint,
};

const GROUP_WINDOW: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

struct Change {
    at: usize,
    removed: String,
    inserted: String,
}

struct Transaction {
    changes: Vec<Change>,
    before: Vec<Selection>,
    after: Vec<Selection>,
    typing: bool,
    time: Instant,
}

const MANY: usize = 200;

pub struct Buffer {
    pub rope: Rope,
    pub lang: &'static Lang,
    pub syntax: Syntax,
    pub version: usize,
    pub selections: Vec<Selection>,
    pub lsp_changes: Vec<Value>,
    pub indent: String,
    pub folds: Vec<(usize, usize)>,
    pub hidden: Hidden,
    pub crlf: bool,
    pub pin: Option<(usize, usize)>,
    pub tracked: Vec<Option<usize>>,
    pub hints: Vec<Hint>,
    pub tokens: Vec<(Range<usize>, Kind)>,
    pub breaks: Vec<usize>,
    pub nail: usize,
    pub fixed: Vec<Range<usize>>,
    marks: Vec<(char, usize)>,
    saved: Option<usize>,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
}

impl Buffer {
    pub fn new(text: &str, lang: &'static Lang) -> Self {
        let crlf = text.contains("\r\n");
        let rope = if crlf {
            Rope::from_str(&text.replace("\r\n", "\n"))
        } else {
            Rope::from_str(text)
        };
        Self {
            indent: detect_indent(text).unwrap_or("    ".into()),
            syntax: Syntax::default(),
            rope,
            lang,
            version: 0,
            selections: vec![Selection::default()],
            lsp_changes: Vec::new(),
            folds: Vec::new(),
            hidden: Hidden::default(),
            crlf,
            pin: None,
            tracked: Vec::new(),
            hints: Vec::new(),
            tokens: Vec::new(),
            breaks: Vec::new(),
            nail: 0,
            fixed: Vec::new(),
            marks: Vec::new(),
            saved: Some(0),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
        if let Some(last) = self.undo.last_mut() {
            last.typing = false;
        }
    }

    pub fn mark_changed(&mut self) {
        self.saved = None;
    }

    pub fn become_like(&mut self, wanted: &Rope) {
        let (old, new) = (self.rope.len_bytes(), wanted.len_bytes());
        let most = old.min(new);
        let same = self.rope.bytes().zip(wanted.bytes());
        let mut start = same.take_while(|(a, b)| a == b).count();
        start = self
            .rope
            .char_to_byte(self.rope.byte_to_char(start.min(old)));
        let (mut a, mut b) = (self.rope.bytes_at(old), wanted.bytes_at(new));
        let mut tail = 0;
        while tail < most - start && a.prev() == b.prev() {
            tail += 1;
        }
        let end = new - tail;
        let whole = wanted.byte_to_char(end);
        if wanted.char_to_byte(whole) != end {
            tail = new - wanted.char_to_byte(whole + 1);
        }
        let (range, text) = (
            start..old - tail,
            wanted.byte_slice(start..new - tail).to_string(),
        );
        let place = |at: usize| match at {
            at if at <= range.start => at,
            at if at >= range.end => at + text.len() - range.len(),
            _ => range.start + text.len(),
        };
        let after = self.selections.iter().map(|one| Selection {
            anchor: place(one.anchor),
            head: place(one.head),
        });
        let after = after.collect();
        self.edit(vec![(range, text)], Some(after), true);
    }

    pub fn disk_text(&self) -> String {
        let text = self.rope.to_string();
        if self.crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        }
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.rope.byte_to_line(at.min(self.len()))
    }

    pub fn set_folds(&mut self, folds: Vec<(usize, usize)>) {
        self.folds = folds;
        self.refresh_folds();
    }

    pub fn refresh_folds(&mut self) {
        let lines = self
            .folds
            .iter()
            .map(|(header, end)| self.line_of(*header) + 1..self.line_of(*end) + 1);
        self.hidden = Hidden::new(lines.collect());
    }

    pub fn row_count(&self) -> usize {
        self.line_count() - self.hidden.total()
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.line_count()))
    }

    pub fn line_end(&self, line: usize) -> usize {
        if line + 1 >= self.line_count() {
            self.len()
        } else {
            self.line_start(line + 1) - 1
        }
    }

    pub fn line(&self, line: usize) -> String {
        self.slice(self.line_start(line)..self.line_end(line))
            .to_string()
    }

    pub fn slice(&self, range: Range<usize>) -> RopeSlice<'_> {
        self.rope.byte_slice(range)
    }

    pub fn clip(&self, at: usize) -> usize {
        self.rope
            .char_to_byte(self.rope.byte_to_char(at.min(self.len())))
    }

    pub fn char_after(&self, at: usize) -> Option<char> {
        (at < self.len()).then(|| self.rope.char(self.rope.byte_to_char(at)))
    }

    pub fn char_before(&self, at: usize) -> Option<char> {
        (at > 0).then(|| self.rope.char(self.rope.byte_to_char(at) - 1))
    }

    pub fn next(&self, at: usize) -> usize {
        self.char_after(at).map_or(at, |c| at + c.len_utf8())
    }

    pub fn previous(&self, at: usize) -> usize {
        self.char_before(at).map_or(at, |c| at - c.len_utf8())
    }

    pub fn word_right(&self, mut at: usize) -> usize {
        let Some(first) = self.char_after(at) else {
            return at;
        };
        if first == '\n' {
            return at + 1;
        }
        while self
            .char_after(at)
            .is_some_and(|c| c.is_whitespace() && c != '\n')
        {
            at = self.next(at);
        }
        let Some(class) = self.char_after(at).map(class) else {
            return at;
        };
        while class != 0 && self.char_after(at).is_some_and(|c| self::class(c) == class) {
            at = self.next(at);
        }
        at
    }

    pub fn word_left(&self, mut at: usize) -> usize {
        if self.char_before(at) == Some('\n') {
            return at - 1;
        }
        while self
            .char_before(at)
            .is_some_and(|c| c.is_whitespace() && c != '\n')
        {
            at = self.previous(at);
        }
        let Some(class) = self.char_before(at).map(class) else {
            return at;
        };
        while class != 0
            && self
                .char_before(at)
                .is_some_and(|c| self::class(c) == class)
        {
            at = self.previous(at);
        }
        at
    }

    pub fn word_at(&self, at: usize) -> Range<usize> {
        let (mut start, mut end) = (at, at);
        let inside = |c: Option<char>| c.is_some_and(is_word);
        while inside(self.char_before(start)) {
            start = self.previous(start);
        }
        while inside(self.char_after(end)) {
            end = self.next(end);
        }
        start..end
    }

    pub fn lsp_position(&self, at: usize) -> Value {
        let line = self.line_of(at);
        let start = self.rope.byte_to_char(self.line_start(line));
        let character = self.rope.char_to_utf16_cu(self.rope.byte_to_char(at))
            - self.rope.char_to_utf16_cu(start);
        json!({ "line": line, "character": character })
    }

    pub fn from_lsp(&self, position: &Value) -> usize {
        let line = position["line"].as_u64().unwrap_or(0) as usize;
        if line >= self.line_count() {
            return self.len();
        }
        let start = self
            .rope
            .char_to_utf16_cu(self.rope.byte_to_char(self.line_start(line)));
        let target = start + position["character"].as_u64().unwrap_or(0) as usize;
        let char = self
            .rope
            .utf16_cu_to_char(target.min(self.rope.len_utf16_cu()));
        self.rope.char_to_byte(char).min(self.line_end(line))
    }

    pub fn lsp_range(&self, range: &Value) -> Range<usize> {
        let start = self.from_lsp(&range["start"]);
        start..self.from_lsp(&range["end"]).max(start)
    }

    fn splice(&mut self, range: Range<usize>, text: &str) -> String {
        let start_position = syntax::point(&self.rope, range.start);
        let old_end_position = syntax::point(&self.rope, range.end);
        self.lsp_changes.push(json!({
            "range": { "start": self.lsp_position(range.start), "end": self.lsp_position(range.end) },
            "text": text,
        }));
        self.folds.retain_mut(|(header, end)| {
            let shift = |at: usize| at - range.len() + text.len();
            if range.end <= *header {
                (*header, *end) = (shift(*header), shift(*end));
                return true;
            }
            range.start > *end
        });
        let moved = |at: usize| {
            if at >= range.end {
                at - range.len() + text.len()
            } else {
                at.min(range.start)
            }
        };
        for at in &mut self.breaks {
            if *at > range.start || *at == range.end && text.ends_with('\n') {
                *at = moved(*at);
            }
        }
        self.nail = moved(self.nail);
        for (_, at) in &mut self.marks {
            if *at > range.start {
                *at = moved(*at);
            }
        }
        self.hints
            .retain(|hint| hint.at <= range.start || hint.at >= range.end);
        for hint in &mut self.hints {
            if hint.at > range.start {
                hint.at = moved(hint.at);
            }
        }
        self.tokens
            .retain(|(token, _)| token.end <= range.start || token.start >= range.end);
        for (token, _) in &mut self.tokens {
            if token.start >= range.end {
                *token = moved(token.start)..moved(token.end);
            }
        }
        for one in self.fixed.iter_mut().rev() {
            if range.end > one.start {
                break;
            }
            *one = moved(one.start)..moved(one.end);
        }
        for at in &mut self.tracked {
            let gone = at.is_some_and(|at| range.start <= at && at < range.end);
            *at = at.filter(|_| !gone).map(|at| {
                if at > range.start || at == range.start && !text.is_empty() && text.ends_with('\n')
                {
                    moved(at)
                } else {
                    at
                }
            });
        }
        if let Some((from, to)) = &mut self.pin {
            if range.end < *from {
                (*from, *to) = (moved(*from), moved(*to));
            } else if range.start <= *to {
                *to = (*to).max(range.end) - range.len() + text.len();
                *from = (*from).min(range.start);
            }
        }
        let removed = self.slice(range.clone()).to_string();
        let start = self.rope.byte_to_char(range.start);
        self.rope.remove(start..self.rope.byte_to_char(range.end));
        self.rope.insert(start, text);
        let new_end_byte = range.start + text.len();
        self.syntax.edit(&InputEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position: syntax::point(&self.rope, new_end_byte),
        });
        removed
    }

    pub fn edit(
        &mut self,
        mut edits: Vec<(Range<usize>, String)>,
        after: Option<Vec<Selection>>,
        typing: bool,
    ) {
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        let mut end = 0;
        edits.retain(|(range, _)| {
            let keep = range.start >= end;
            end = end.max(range.end);
            let next = self.fixed.partition_point(|one| one.end <= range.start);
            keep && self
                .fixed
                .get(next)
                .is_none_or(|one| one.start >= range.end)
        });
        if !self.fixed.is_empty() && edits.len() > MANY {
            self.tokens.clear();
        }
        if edits.is_empty() {
            return;
        }
        let before = self.selections.clone();
        let mut shift = 0isize;
        let mut carets = Vec::with_capacity(edits.len());
        for (range, text) in &edits {
            let at = (range.start as isize + shift) as usize + text.len();
            carets.push(Selection::caret(at));
            shift += text.len() as isize - range.len() as isize;
        }
        let changes: Vec<_> = edits
            .into_iter()
            .rev()
            .map(|(range, inserted)| Change {
                at: range.start,
                removed: self.splice(range, &inserted),
                inserted,
            })
            .collect();
        self.selections = after.unwrap_or(carets);
        self.normalize();
        self.version += 1;
        if self.saved.is_some_and(|saved| saved > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        let now = Instant::now();
        let group = typing
            && self.saved != Some(self.undo.len())
            && self.undo.last().is_some_and(|last| {
                last.typing && last.after == before && now - last.time < GROUP_WINDOW
            });
        if group && let Some(last) = self.undo.last_mut() {
            last.changes.extend(changes);
            last.after = self.selections.clone();
            last.time = now;
        } else {
            let after = self.selections.clone();
            self.undo.push(Transaction {
                changes,
                before,
                after,
                typing,
                time: now,
            });
        }
    }

    pub fn mark(&mut self, name: char, at: usize) {
        self.marks.retain(|(known, _)| *known != name);
        self.marks.push((name, at));
    }

    pub fn marked(&self, name: char) -> Option<usize> {
        self.marks
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, at)| (*at).min(self.len()))
    }

    pub fn all_marks(&self) -> &[(char, usize)] {
        &self.marks
    }

    pub fn history(&self) -> usize {
        self.undo.len()
    }

    pub fn group(&mut self, from: usize, before: Option<Vec<Selection>>) {
        if self.undo.len() <= from {
            return;
        }
        let saved_last = self.saved == Some(self.undo.len());
        let mut rest = self.undo.split_off(from).into_iter();
        let Some(mut first) = rest.next() else {
            return;
        };
        for next in rest {
            first.changes.extend(next.changes);
            first.after = next.after;
        }
        first.before = before.unwrap_or(first.before);
        first.typing = false;
        self.undo.push(first);
        if self.saved.is_some_and(|saved| saved > from) {
            self.saved = saved_last.then_some(self.undo.len());
        }
    }

    pub fn next_change(&self, redo: bool) -> Option<(usize, usize, Option<usize>)> {
        let found = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        }?;
        let first = found.changes.iter().min_by_key(|change| change.at)?;
        let lines = first.inserted.starts_with('\n') || first.removed.starts_with('\n');
        let restored = |change: &Change| {
            if redo {
                change.inserted.len()
            } else {
                change.removed.len()
            }
        };
        let gone = found.changes.iter().all(|change| restored(change) == 0)
            && (lines
                || found.changes.iter().all(|change| {
                    change.inserted.ends_with('\n') || change.removed.ends_with('\n')
                }));
        let end = found
            .changes
            .iter()
            .map(|change| change.at + restored(change))
            .max()?;
        Some((
            first.at + lines as usize,
            if gone { usize::MAX } else { end },
            found.before.first().map(|selection| selection.head),
        ))
    }

    pub fn undo(&mut self) -> bool {
        let Some(transaction) = self.undo.pop() else {
            return false;
        };
        if !self.fixed.is_empty() && transaction.changes.len() > MANY {
            self.tokens.clear();
        }
        for change in transaction.changes.iter().rev() {
            self.splice(
                change.at..change.at + change.inserted.len(),
                &change.removed,
            );
        }
        self.selections = transaction.before.clone();
        self.version += 1;
        self.redo.push(transaction);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(transaction) = self.redo.pop() else {
            return false;
        };
        for change in &transaction.changes {
            self.splice(
                change.at..change.at + change.removed.len(),
                &change.inserted,
            );
        }
        self.selections = transaction.after.clone();
        self.version += 1;
        self.undo.push(transaction);
        true
    }

    pub fn replace_all(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        let old = self.rope.to_string();
        let edits = similar::TextDiff::from_lines(&old, &text);
        let (old_lines, new_lines) = (line_offsets(&old), line_offsets(&text));
        let edits: Vec<_> = edits
            .ops()
            .iter()
            .filter(|op| op.tag() != similar::DiffTag::Equal)
            .map(|op| {
                let (from, to) = (op.old_range(), op.new_range());
                (
                    old_lines[from.start]..old_lines[from.end],
                    text[new_lines[to.start]..new_lines[to.end]].to_string(),
                )
            })
            .collect();
        let head = self.selections[0].head;
        let line = self.line_of(head);
        let column = head - self.line_start(line);
        self.edit(edits, None, false);
        let line = line.min(self.line_count() - 1);
        let at = self.clip((self.line_start(line) + column).min(self.line_end(line)));
        self.selections = vec![Selection::caret(at)];
    }

    pub fn normalize(&mut self) {
        let len = self.len();
        for selection in &mut self.selections {
            selection.anchor = selection.anchor.min(len);
            selection.head = selection.head.min(len);
        }
        if self.selections.len() < 2 {
            return;
        }
        self.selections
            .sort_by_key(|selection| selection.range().start);
        let mut merged: Vec<Selection> = Vec::with_capacity(self.selections.len());
        for selection in self.selections.drain(..) {
            let range = selection.range();
            match merged.last_mut() {
                Some(last)
                    if range.start < last.range().end
                        || range == last.range()
                        || (range.start == last.range().end
                            && (range.is_empty() || last.is_empty())) =>
                {
                    let union = last.range().start..last.range().end.max(range.end);
                    *last = if selection.head < selection.anchor {
                        Selection {
                            anchor: union.end,
                            head: union.start,
                        }
                    } else {
                        Selection {
                            anchor: union.start,
                            head: union.end,
                        }
                    };
                }
                _ => merged.push(selection),
            }
        }
        self.selections = merged;
    }

    pub fn matching_bracket(&self, at: usize) -> Option<(usize, usize)> {
        const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
        const LIMIT: usize = 20_000;
        let candidates = [
            self.char_after(at).map(|c| (at, c)),
            self.char_before(at).map(|c| (self.previous(at), c)),
        ];
        for (at, c) in candidates.into_iter().flatten() {
            let start = self.rope.byte_to_char(at);
            let mut depth = 0usize;
            if let Some((open, close)) = PAIRS.iter().find(|pair| pair.0 == c) {
                let mut byte = at;
                for next in self.rope.chars_at(start).take(LIMIT) {
                    depth += (next == *open) as usize;
                    depth -= (next == *close) as usize;
                    if depth == 0 {
                        return Some((at, byte));
                    }
                    byte += next.len_utf8();
                }
            } else if let Some((open, close)) = PAIRS.iter().find(|pair| pair.1 == c) {
                let mut byte = self.next(at);
                for next in self.rope.chars_at(start + 1).reversed().take(LIMIT) {
                    byte -= next.len_utf8();
                    depth += (next == *close) as usize;
                    depth -= (next == *open) as usize;
                    if depth == 0 {
                        return Some((byte, at));
                    }
                }
            }
        }
        None
    }
}

fn line_offsets(text: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    offsets.extend(text.match_indices('\n').map(|(ix, _)| ix + 1));
    if offsets.last() != Some(&text.len()) {
        offsets.push(text.len());
    }
    offsets
}

pub fn detect_indent(text: &str) -> Option<String> {
    for line in text.lines().take(2000) {
        if line.starts_with('\t') {
            return Some("\t".into());
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if (spaces == 2 || spaces == 4) && spaces < line.len() && !line[spaces..].starts_with('*') {
            return Some(" ".repeat(spaces));
        }
    }
    None
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn class(c: char) -> u8 {
    match c {
        c if c.is_whitespace() => 0,
        c if is_word(c) => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        Buffer::new(text, Lang::for_path("a.txt".as_ref()))
    }

    #[test]
    fn a_twin_becomes_like_the_other() {
        for (from, to) in [
            ("one two", "one new two"),
            ("ñandú é", "ñandú è"),
            ("aaa", "aaaa"),
            ("aaaa", "aa"),
            ("", "x"),
            ("x", ""),
            ("a€b", "a₭b"),
        ] {
            let mut buffer = Buffer::new(from, Lang::for_path("a.txt".as_ref()));
            buffer.selections = vec![Selection::caret(from.len())];
            buffer.become_like(&Rope::from_str(to));
            assert_eq!(buffer.rope.to_string(), to);
            assert!(buffer.selections[0].head <= to.len(), "{from} {to}");
            buffer.undo();
            assert_eq!(buffer.rope.to_string(), from);
        }
    }

    #[test]
    fn multi_cursor_edit_and_undo() {
        let mut buffer = buffer("aa\nbb\n");
        buffer.selections = vec![Selection::caret(0), Selection::caret(3)];
        buffer.edit(vec![(0..0, "é".into()), (3..3, "é".into())], None, true);
        assert_eq!(buffer.rope.to_string(), "éaa\nébb\n");
        assert_eq!(
            buffer.selections,
            [Selection::caret(2), Selection::caret(7)]
        );
        buffer.edit(vec![(2..2, "x".into()), (7..7, "x".into())], None, true);
        assert!(buffer.is_dirty());
        assert!(buffer.undo());
        assert_eq!(buffer.rope.to_string(), "aa\nbb\n");
        assert!(!buffer.is_dirty());
        assert!(buffer.redo());
        assert_eq!(buffer.rope.to_string(), "éxaa\néxbb\n");
    }

    #[test]
    fn saving_splits_undo_groups() {
        let mut buffer = buffer("");
        buffer.edit(vec![(0..0, "a".into())], None, true);
        buffer.mark_saved();
        buffer.edit(vec![(1..1, "b".into())], None, true);
        assert!(buffer.is_dirty());
        buffer.undo();
        assert!(!buffer.is_dirty());
        buffer.undo();
        buffer.edit(vec![(0..0, "c".into())], None, true);
        assert!(buffer.is_dirty());
    }

    #[test]
    fn crlf_lsp_and_reload() {
        let mut buffer = buffer("a😀b\r\nc\r\n");
        assert_eq!(buffer.disk_text(), "a😀b\r\nc\r\n");
        assert_eq!(buffer.lsp_position(5), json!({"line": 0, "character": 3}));
        assert_eq!(buffer.from_lsp(&json!({"line": 0, "character": 3})), 5);
        buffer.replace_all("a😀b\nnew\nc");
        assert_eq!(buffer.rope.to_string(), "a😀b\nnew\nc");
        buffer.replace_all("");
        assert_eq!(buffer.len(), 0);
        buffer.replace_all("x");
        assert_eq!(buffer.rope.to_string(), "x");
    }

    #[test]
    fn brackets_and_words() {
        let buffer = buffer("fn(a, [b]) foo_bar");
        assert_eq!(buffer.matching_bracket(2), Some((2, 9)));
        assert_eq!(buffer.matching_bracket(10), Some((2, 9)));
        assert_eq!(buffer.word_at(13), 11..18);
        assert_eq!(buffer.word_left(18), 11);
        assert_eq!(buffer.word_right(10), 18);
    }
}
