use std::{
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{AppContext, Context, Entity, SharedString};
use serde_json::{Value, json};

use super::{
    Editor,
    buffer::{Buffer, Selection},
    syntax::Kind,
};
use crate::{git::Git, viewer::markdown};

pub const AROUND: usize = 2;
const BESIDE: usize = 4;
pub const MOST: usize = 5_000;
const GAP: &str = "\n…\n";

pub struct Excerpt {
    pub path: PathBuf,
    first: usize,
    was: String,
}

pub struct Part {
    first: usize,
    was: String,
    now: String,
}

pub struct Wanted {
    pub path: PathBuf,
    pub label: String,
    pub text: Option<String>,
}

#[derive(Default)]
pub struct Page {
    text: String,
    fixed: Vec<Range<usize>>,
    excerpts: Vec<Excerpt>,
    pub found: Vec<Selection>,
}

fn size(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.split('\n').count()
    }
}

pub fn gather(
    files: Vec<Wanted>,
    around: usize,
    find: impl Fn(&Path, &str) -> Vec<Range<usize>>,
) -> Page {
    let mut page = Page::default();
    for file in files {
        let room = MOST.saturating_sub(page.found.len());
        if room == 0 {
            break;
        }
        let read = || std::fs::read_to_string(&file.path).ok();
        let Some(text) = file.text.or_else(read) else {
            continue;
        };
        let text = text.replace("\r\n", "\n");
        let body = text.strip_suffix('\n').unwrap_or(&text);
        let breaks = body.match_indices('\n').map(|(at, _)| at + 1);
        let starts: Vec<usize> = std::iter::once(0).chain(breaks).collect();
        let line_of = |at: usize| starts.partition_point(|start| *start <= at) - 1;
        let mut hits = find(&file.path, &text);
        hits.truncate(room);
        let mut spans: Vec<Range<usize>> = Vec::new();
        for hit in &hits {
            let last = line_of(hit.end.saturating_sub(1).max(hit.start));
            let to = (last + around + 1).min(starts.len());
            let from = line_of(hit.start).saturating_sub(around);
            match spans.last_mut() {
                Some(span) if from <= span.end => span.end = span.end.max(to),
                _ => spans.push(from..to),
            }
        }
        let mut hits = hits.into_iter().peekable();
        for (ix, span) in spans.into_iter().enumerate() {
            let from = page.text.len();
            match ix {
                0 if from == 0 => {}
                0 => page.text.push_str("\n\n"),
                _ => page.text.push_str(GAP),
            }
            if ix == 0 {
                page.text.push_str(&file.label);
                page.text.push('\n');
            }
            let at = page.text.len();
            page.fixed.push(from..at);
            let start = starts[span.start];
            let end = starts.get(span.end).map_or(body.len(), |next| next - 1);
            let was = body[start..end].to_string();
            while let Some(hit) = hits.next_if(|hit| hit.start <= end) {
                page.found.push(Selection {
                    anchor: at + hit.start - start,
                    head: at + hit.end.min(end) - start,
                });
            }
            page.text.push_str(&was);
            page.excerpts.push(Excerpt {
                path: file.path.clone(),
                first: span.start,
                was,
            });
        }
    }
    page
}

fn changed(first: usize, was: &str, now: &str) -> Part {
    let old: Vec<&str> = was.split('\n').take(size(was)).collect();
    let new: Vec<&str> = now.split('\n').take(size(now)).collect();
    let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let ends = old[same..].iter().rev().zip(new[same..].iter().rev());
    let after = ends.take_while(|(a, b)| a == b).count();
    let (top, bottom) = (same.saturating_sub(BESIDE), after.saturating_sub(BESIDE));
    Part {
        first: first + top,
        was: old[top..old.len() - bottom].join("\n"),
        now: new[top..new.len() - bottom].join("\n"),
    }
}

pub fn put(text: &str, parts: &[Part]) -> Option<String> {
    let bare = |line: &str| {
        line.trim_end_matches('\n')
            .trim_end_matches('\r')
            .to_string()
    };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
    let mut top = lines.len();
    for part in parts.iter().rev() {
        let was: Vec<&str> = part.was.split('\n').take(size(&part.was)).collect();
        let fits = |at: usize| {
            at + was.len() <= top && (0..was.len()).all(|ix| bare(&lines[at + ix]) == was[ix])
        };
        let first = if fits(part.first) {
            part.first
        } else {
            let mut places = (0..top).filter(|at| !was.is_empty() && fits(*at));
            places.next().filter(|_| places.next().is_none())?
        };
        let end = first + was.len();
        let near = lines[first..]
            .iter()
            .chain(&lines)
            .find(|line| line.ends_with('\n'));
        let mark = match near {
            Some(line) if line.ends_with("\r\n") => "\r\n",
            _ => "\n",
        };
        let open = lines
            .get(end - was.len().min(1))
            .is_some_and(|line| !line.ends_with('\n'));
        let mut new: Vec<String> = part
            .now
            .split('\n')
            .take(size(&part.now))
            .map(|line| format!("{line}{mark}"))
            .collect();
        if open && let Some(last) = new.last_mut() {
            last.truncate(last.len() - mark.len());
        }
        lines.splice(first..end, new);
        top = first;
    }
    Some(lines.concat())
}

impl Editor {
    pub fn for_results(
        title: SharedString,
        page: Page,
        git: Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(None, &page.text, None, git, cx);
        this.title = title;
        this.buffer.fixed = page.fixed;
        this.buffer.selections = page.found;
        this.buffer.normalize();
        this.results = Some(page.excerpts);
        this.color_results(cx);
        this
    }

    pub fn change_results(
        &mut self,
        change: impl Fn(&Path, &str) -> String,
        cx: &mut Context<Self>,
    ) -> usize {
        let Some(excerpts) = &self.results else {
            return 0;
        };
        let mut edits = Vec::new();
        let mut selections = Vec::new();
        let mut shift = 0isize;
        for one in &self.buffer.selections {
            let range = one.range();
            let old = self.buffer.slice(range.clone()).to_string();
            let new = change(&excerpts[self.excerpt_at(range.end)].path, &old);
            if new == old {
                continue;
            }
            let anchor = range.start.saturating_add_signed(shift);
            selections.push(Selection {
                anchor,
                head: anchor + new.len(),
            });
            shift += new.len() as isize - old.len() as isize;
            edits.push((range, new));
        }
        let count = edits.len();
        if count > 0 {
            self.buffer.edit(edits, None, false);
            self.buffer.selections = selections;
            self.buffer.normalize();
            self.edited(cx);
        }
        count
    }

    fn body_of(buffer: &Buffer, ix: usize) -> Range<usize> {
        let next = buffer.fixed.get(ix + 1).map(|head| head.start);
        buffer.fixed[ix].end..next.unwrap_or(buffer.len())
    }

    fn excerpt_at(&self, at: usize) -> usize {
        let heads = &self.buffer.fixed;
        heads.partition_point(|head| head.start < at).max(1) - 1
    }

    pub fn is_heading(&self, line: usize) -> bool {
        let at = self.buffer.line_end(line);
        self.results.is_some()
            && self
                .buffer
                .fixed
                .get(self.excerpt_at(at))
                .is_some_and(|head| at < head.end && (at > head.start || head.start == 0))
    }

    pub fn number_of(&self, line: usize) -> Option<usize> {
        let Some(excerpts) = &self.results else {
            return Some(line + 1);
        };
        let at = self.buffer.line_end(line);
        let ix = self.excerpt_at(at);
        let start = self.buffer.fixed.get(ix)?.end;
        (at >= start).then(|| excerpts[ix].first + line - self.buffer.line_of(start) + 1)
    }

    pub fn most_lines(&self) -> usize {
        let excerpts = self.results.iter().flatten();
        let ends = excerpts.map(|one| one.first + size(&one.was));
        ends.max().unwrap_or(self.buffer.line_count())
    }

    pub fn place_of(&self, at: usize) -> Option<(PathBuf, Value)> {
        let line = self.buffer.line_of(at);
        let ix = self.excerpt_at(self.buffer.line_end(line));
        let excerpt = self.results.as_ref()?.get(ix)?;
        let (line, column) = match self.number_of(line) {
            Some(number) => (
                number - 1,
                self.buffer.lsp_position(at)["character"].clone(),
            ),
            None => (excerpt.first, json!(0)),
        };
        Some((
            excerpt.path.clone(),
            json!({ "start": { "line": line, "character": column } }),
        ))
    }

    pub fn changed_results(&self) -> Vec<(PathBuf, Vec<Part>)> {
        let mut out: Vec<(PathBuf, Vec<Part>)> = Vec::new();
        for (ix, one) in self.results.iter().flatten().enumerate() {
            let now = self
                .buffer
                .slice(Self::body_of(&self.buffer, ix))
                .to_string();
            if now == one.was {
                continue;
            }
            let part = changed(one.first, &one.was, &now);
            match out.last_mut() {
                Some((path, parts)) if *path == one.path => parts.push(part),
                _ => out.push((one.path.clone(), vec![part])),
            }
        }
        out
    }

    pub fn results_saved(&mut self, paths: &[PathBuf]) {
        let mut shift = (PathBuf::new(), 0isize);
        for (ix, one) in self.results.iter_mut().flatten().enumerate() {
            if !paths.contains(&one.path) {
                continue;
            }
            if shift.0 != one.path {
                shift = (one.path.clone(), 0);
            }
            let now = self
                .buffer
                .slice(Self::body_of(&self.buffer, ix))
                .to_string();
            one.first = one.first.saturating_add_signed(shift.1);
            shift.1 += size(&now) as isize - size(&one.was) as isize;
            one.was = now;
        }
    }

    pub fn color_results(&mut self, cx: &mut Context<Self>) {
        let Some(excerpts) = &self.results else {
            return;
        };
        let version = self.buffer.version;
        let (rope, heads) = (self.buffer.rope.clone(), self.buffer.fixed.clone());
        let parts: Vec<_> = excerpts
            .iter()
            .enumerate()
            .map(|(ix, one)| {
                let kind = one.path.extension().unwrap_or_default();
                let kind = kind.to_string_lossy().to_lowercase();
                (Self::body_of(&self.buffer, ix), kind)
            })
            .collect();
        self.coloring = Some(cx.spawn(async move |this, cx| {
            if version > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
            }
            let work =
                cx.background_spawn(async move {
                    let mut tokens = Vec::new();
                    for (head, (body, kind)) in heads.into_iter().zip(parts) {
                        let from = rope.byte_to_char(body.start);
                        let text = rope.slice(from..rope.byte_to_char(body.end)).to_string();
                        let runs = markdown::colored(&text, &kind).1.into_iter();
                        tokens.push((head, Kind::Function));
                        tokens.extend(runs.filter(|(_, kind)| *kind != Kind::Plain).map(
                            |(run, kind)| (body.start + run.start..body.start + run.end, kind),
                        ));
                    }
                    tokens
                });
            let tokens = work.await;
            this.update(cx, |this, cx| {
                if this.buffer.version == version {
                    this.buffer.tokens = tokens;
                    this.highlight_version += 1;
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{pattern, syntax::Lang};

    fn part(first: usize, was: &str, now: &str) -> Part {
        let (was, now) = (was.into(), now.into());
        Part { first, was, now }
    }

    #[test]
    fn gathers_what_is_around() {
        let text = "1\n2\n3 x\n4\n5\n6\n7\n8\n9 x\n";
        let wanted = |label: &str| Wanted {
            path: label.into(),
            label: label.into(),
            text: Some(text.replace('\n', "\r\n")),
        };
        let page = gather(vec![wanted("a.rs"), wanted("b.rs")], AROUND, |_, text| {
            let x = pattern("x", false, false, false).unwrap();
            x.find_iter(text).map(|hit| hit.range()).collect()
        });
        assert!(
            page.text
                .starts_with("a.rs\n1\n2\n3 x\n4\n5\n…\n7\n8\n9 x\n\nb.rs\n1\n")
        );
        let firsts: Vec<_> = page.excerpts.iter().map(|one| one.first).collect();
        assert_eq!(firsts, [0, 6, 0, 6]);
        assert!(page.found.iter().all(|one| &page.text[one.range()] == "x"));

        let mut buffer = Buffer::new(&page.text, Lang::for_path("a".as_ref()));
        buffer.fixed = page.fixed.clone();
        let heads = |buffer: &Buffer| -> Vec<String> {
            let heads = buffer.fixed.iter();
            heads
                .map(|head| buffer.slice(head.clone()).to_string())
                .collect()
        };
        let before = heads(&buffer);
        let edits = page
            .found
            .iter()
            .map(|one| (one.range(), "long\ny".to_string()));
        buffer.edit(edits.collect(), None, false);
        assert_eq!(heads(&buffer), before);
        let end = buffer.fixed[1].start;
        buffer.edit(
            vec![(end..end, "!".into()), (end..end + 1, String::new())],
            None,
            false,
        );
        assert_eq!(heads(&buffer), before);
        let whole = buffer.len();
        buffer.edit(vec![(0..whole, String::new())], None, false);
        assert_eq!(heads(&buffer), before);
        while buffer.undo() {}
        assert_eq!(buffer.rope.to_string(), page.text);
        assert_eq!(buffer.fixed, page.fixed);
    }

    #[test]
    fn keeps_what_changed_and_little_else() {
        let old: Vec<String> = (0..40).map(|line| line.to_string()).collect();
        let mut new = old.clone();
        new.splice(20..21, ["a".to_string(), "b".to_string()]);
        let one = changed(100, &old.join("\n"), &new.join("\n"));
        assert_eq!(
            (one.first, one.was.as_str()),
            (116, "16\n17\n18\n19\n20\n21\n22\n23\n24")
        );
        assert_eq!(one.now, "16\n17\n18\n19\na\nb\n21\n22\n23\n24");
        let one = changed(0, "a\na\na", "a\na");
        assert_eq!((one.was.as_str(), one.now.as_str()), ("a\na\na", "a\na"));
        let file = |label: &str| Wanted {
            path: label.into(),
            label: label.into(),
            text: Some("a ñ\nb\n".into()),
        };
        let page = gather(vec![file("a")], 0, |_, _| std::iter::once(2..4).collect());
        assert_eq!(&page.text[page.found[0].range()], "ñ");
        assert_eq!(page.text, "a\na ñ");
    }

    #[test]
    fn writes_only_its_lines() {
        let parts = [part(0, "a", "A\nB"), part(2, "c", "")];
        assert_eq!(put("a\r\nb\nc", &parts).unwrap(), "A\r\nB\r\nb\n");
        assert_eq!(put("0\na\nb\nc\n", &parts).unwrap(), "0\nA\nB\nb\n");
        assert_eq!(put("b", &[part(0, "b", "x\ny")]).unwrap(), "x\ny");
        assert!(put("z\nb\nz\n", &parts).is_none());
        assert!(put("0\na\na\n", &[part(0, "a", "b")]).is_none());
        assert_eq!(put("a\nb\n", &[part(1, "", "x")]).unwrap(), "a\nx\nb\n");
    }
}
