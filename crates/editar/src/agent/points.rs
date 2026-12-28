use gpui::PromptLevel;

use super::*;
use crate::git;

#[derive(Clone)]
pub struct Seed {
    pub session: String,
    pub cursor: Option<String>,
}

struct Point {
    keep: usize,
    seed: Option<Seed>,
}

pub struct Undo {
    session: Option<String>,
    tree: Option<String>,
    keep: usize,
    entries: Vec<Entry>,
    cursors: BTreeMap<usize, Seed>,
    trees: BTreeMap<usize, String>,
    children: Vec<children::Child>,
}

impl AgentPanel {
    pub(super) fn say(&mut self, text: String, labels: Vec<SharedString>, cx: &mut Context<Self>) {
        self.push(Entry::User(text.into(), labels), cx);
        self.mark(cx);
    }

    pub(super) fn mark(&mut self, cx: &mut Context<Self>) {
        let ix = self.entries.len() - 1;
        if let Some(seed) = self.awaited.take() {
            self.cursors.insert(ix, seed);
        }
        if !matches!(self.phase, Phase::Ready | Phase::Working)
            || crate::remote::Place::of(&self.root).is_some()
        {
            return;
        }
        let (root, generation) = (self.root.clone(), self.generation);
        let taken = git::query(cx, move || git::snapshot(&root));
        cx.spawn(async move |this, cx| {
            let Ok(tree) = taken.await else {
                return;
            };
            this.update(cx, |this, _| {
                let late = this.entries.iter().skip(ix).any(|entry| {
                    matches!(entry, Entry::Child(_))
                        || matches!(entry, Entry::Tool(tool) if !["read", "search", "think"].contains(&tool.kind.as_str()))
                });
                if this.generation == generation && !late {
                    this.trees.insert(ix, tree);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn cursor_news(&mut self, session: &str, update: &Value) {
        let Some(id) = update["cursorId"].as_str() else {
            return;
        };
        if update["capabilities"]["fork"].is_null() {
            return self
                .cursors
                .retain(|_, seed| seed.cursor.as_deref() != Some(id));
        }
        let seed = Seed {
            session: session.into(),
            cursor: Some(id.into()),
        };
        let anchor = &update["anchor"];
        if anchor["type"] == "user_message" && anchor["position"] == "before" {
            self.awaited = Some(seed);
            return;
        }
        let ix = self.entries.len().saturating_sub(1);
        if matches!(self.entries.last(), Some(Entry::User(..))) && self.first_said() != Some(ix) {
            self.cursors.entry(ix).or_insert(seed);
        }
    }

    fn first_said(&self) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| matches!(entry, Entry::User(..)))
    }

    fn point(&self, ix: usize) -> Option<Point> {
        if !self.forks || self.watched.is_some() {
            return None;
        }
        let keep = match self.entries.get(ix)? {
            Entry::User(..) => ix,
            Entry::Agent(_) => {
                let mut later = self.entries.iter().enumerate().skip(ix);
                let next = later.find(|(_, entry)| matches!(entry, Entry::User(..)));
                match next {
                    Some((next, _)) => next,
                    None => {
                        let session = self.session.clone()?;
                        return (self.phase != Phase::Working).then_some(Point {
                            keep: self.entries.len(),
                            seed: Some(Seed {
                                session,
                                cursor: None,
                            }),
                        });
                    }
                }
            }
            _ => return None,
        };
        let seed = self.cursors.get(&keep).cloned();
        let whole = !self.side || self.named.is_some();
        (seed.is_some() || self.first_said() == Some(keep) && whole).then_some(Point { keep, seed })
    }

    pub fn can_go_back(&self, ix: usize) -> bool {
        matches!(self.entries.get(ix), Some(Entry::User(..))) && self.point(ix).is_some()
    }

    pub fn can_branch(&self, ix: usize) -> bool {
        self.point(ix).is_some_and(|point| point.seed.is_some())
    }

    pub fn branch(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Point {
            keep,
            seed: Some(seed),
        }) = self.point(ix)
        else {
            return;
        };
        let name: String = self.plain(ix).chars().take(60).collect();
        let draft = match self.entries.get(ix) {
            Some(Entry::User(text, _)) => split_quote(text).1.to_string(),
            _ => String::new(),
        };
        let mut entries = self.entries[..keep].to_vec();
        for entry in &mut entries {
            if let Entry::Tool(tool) = entry {
                tool.permission = None;
            }
        }
        let cursors: BTreeMap<_, _> = self.cursors.range(..keep).map(both).collect();
        let trees: BTreeMap<_, _> = self.trees.range(..keep).map(both).collect();
        let (workspace, panel) = (self.workspace.clone(), cx.entity());
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |this, cx| {
                    let side = this.open_side(panel, None, window, cx);
                    side.update(cx, |side, cx| {
                        side.list.splice(0..0, entries.len());
                        (side.entries, side.cursors, side.trees) = (entries, cursors, trees);
                        side.named = Some(name);
                        side.awaited = seed.cursor.is_some().then(|| seed.clone());
                        side.seed = Some(seed);
                        side.follow = true;
                        side.scroll_down();
                        side.draft(draft, window, cx);
                        side.opened(cx);
                    });
                })
                .ok();
        });
    }

    pub fn go_back(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_go_back(ix) {
            return;
        }
        let tree = self.trees.get(&ix).cloned();
        let (root, generation) = (self.root.clone(), self.generation);
        let looked = git::query(cx, move || {
            let now = git::snapshot(&root).ok()?;
            let files = git::between(&root, &tree?, &now).ok()?;
            Some((now, files))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looked.await.filter(|(_, files)| !files.is_empty());
            let mut files_too = false;
            if let Some((_, files)) = &found {
                let names: Vec<_> = files.iter().take(8).map(|(_, name)| name.as_str()).collect();
                let more = files.len().saturating_sub(names.len());
                let detail = format!(
                    "{}{}\n\nThese files can return to how they were before this message, also what you changed in them by hand. You can undo it.",
                    names.join("\n"),
                    if more > 0 { format!("\nand {more} more") } else { String::new() }
                );
                let asked = cx.update(|window, cx| {
                    window.prompt(
                        PromptLevel::Info,
                        "Go back to this message?",
                        Some(&detail),
                        &["Chat and files", "Only the chat", "Cancel"],
                        cx,
                    )
                });
                let Ok(asked) = asked else {
                    return;
                };
                match asked.await {
                    Ok(0) => files_too = true,
                    Ok(1) => {}
                    _ => return,
                }
            }
            this.update_in(cx, |this, window, cx| {
                if this.generation == generation && this.can_go_back(ix) {
                    let tree = this.trees.get(&ix).cloned().filter(|_| files_too);
                    let now = found.map(|(now, _)| now).filter(|_| files_too);
                    this.cut(ix, now.clone(), window, cx);
                    if let Some((tree, now)) = tree.zip(now) {
                        this.put_files(now, tree, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn cut(
        &mut self,
        ix: usize,
        tree: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(point) = self.point(ix) else {
            return;
        };
        let Some(Entry::User(text, _)) = self.entries.get(ix) else {
            return;
        };
        let (quotes, said) = split_quote(text);
        let said = said.to_string();
        let quotes: Vec<_> = quotes
            .into_iter()
            .map(|quote| (self.origin(&quote, ix), quote))
            .collect();
        if self.phase == Phase::Working {
            self.stop(cx);
        }
        let session = self.session.take();
        let end = self.entries.len();
        self.list.splice(point.keep..end, 0);
        let cut = self.entries.split_off(point.keep);
        let cursors = self.cursors.split_off(&point.keep);
        let trees = self.trees.split_off(&point.keep);
        self.generation += 1;
        self.origins.retain(|(at, _), _| *at < point.keep);
        let entries = &self.entries;
        let (kept, gone): (Vec<_>, Vec<_>) = self.children.drain(..).partition(|child| {
            entries
                .iter()
                .any(|entry| matches!(entry, Entry::Child(id) if *id == child.id))
        });
        self.children = kept;
        self.gone.extend(gone.iter().map(|child| child.id.clone()));
        self.undo = Some(Undo {
            session,
            tree,
            keep: point.keep,
            entries: cut,
            cursors,
            trees,
            children: gone,
        });
        self.queued.clear();
        (self.picked, self.flash, self.usage) = (None, None, None);
        self.quotes = quotes;
        self.follow = true;
        self.awaited = point.seed.clone();
        self.seed = point.seed;
        if self.rpc.is_some() {
            self.phase = Phase::Starting;
            self.open_session(None, cx);
        }
        self.draft(said, window, cx);
        self.tell(
            "The chat went back. “Agent: Undo going back” brings it all again",
            cx,
        );
    }

    fn tell(&self, text: &'static str, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        cx.defer(move |cx| {
            workspace
                .update(cx, |this, cx| this.toast(text, false, cx))
                .ok();
        });
    }

    fn put_files(&self, from: String, to: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let done = git::query(cx, move || git::put_back(&root, &from, &to));
        cx.spawn(async move |this, cx| {
            if let Err(error) = done.await {
                this.update(cx, |this, cx| this.push(Entry::Issue(error.into()), cx))
                    .ok();
            }
        })
        .detach();
    }

    pub fn undo_going_back(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else {
            return self.tell("There is nothing to undo in this chat", cx);
        };
        if let Some(tree) = undo.tree {
            let root = self.root.clone();
            let now = git::query(cx, move || git::snapshot(&root));
            cx.spawn(async move |this, cx| {
                let now = now.await;
                this.update(cx, |this, cx| match now {
                    Ok(now) => this.put_files(now, tree, cx),
                    Err(error) => this.push(Entry::Issue(error.into()), cx),
                })
                .ok();
            })
            .detach();
        }
        if self.phase == Phase::Working {
            self.stop(cx);
        }
        self.generation += 1;
        self.queued.clear();
        self.quotes.clear();
        let end = self.entries.len();
        self.list.splice(undo.keep..end, undo.entries.len());
        self.entries.truncate(undo.keep);
        self.entries.extend(undo.entries);
        self.cursors.split_off(&undo.keep);
        self.cursors.extend(undo.cursors);
        self.trees.split_off(&undo.keep);
        self.trees.extend(undo.trees);
        self.origins.clear();
        for child in undo.children {
            self.gone.remove(&child.id);
            self.children.push(child);
        }
        (self.awaited, self.seed, self.picked) = (None, None, None);
        self.session = undo.session;
        if self.rpc.is_some() {
            self.phase = Phase::Ready;
        }
        self.input.update(cx, |input, cx| input.clear(cx));
        self.follow = true;
        self.scroll_down();
        cx.notify();
    }
}

fn both<K: Clone, V: Clone>((key, value): (&K, &V)) -> (K, V) {
    (key.clone(), value.clone())
}
