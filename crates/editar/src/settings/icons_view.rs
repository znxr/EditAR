use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    FocusHandle, Focusable, PathPromptOptions, Subscription, UniformListScrollHandle, img,
    uniform_list,
};
use serde_json::{Value, json};
use ui::{EmptyState, prelude::*};

use super::icons;
use crate::{explorer, git, language::store, settings, workspace::act};

const SAMPLE: [&str; 12] = [
    "src/",
    "tests/",
    "main.rs",
    "app.tsx",
    "index.js",
    "server.go",
    "styles.css",
    "index.html",
    "main.py",
    "package.json",
    "README.md",
    "photo.png",
];
const AT_ONCE: usize = 4;
const WAITING: usize = 24;

#[derive(Clone, Default)]
struct Card {
    key: String,
    name: String,
    detail: String,
    from: String,
    url: String,
    page: String,
    downloads: u64,
}

enum Look {
    Waiting,
    Ready(String, Arc<Vec<Option<PathBuf>>>),
    Failed(SharedString),
    Nothing,
}

pub struct IconsView {
    catalog: bool,
    from: usize,
    search: Entity<TextInput>,
    cards: Rc<Vec<Card>>,
    status: Option<Result<(), SharedString>>,
    looks: HashMap<String, Look>,
    queue: Vec<Card>,
    busy: usize,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for IconsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

fn catalog_file() -> PathBuf {
    settings::cache_dir().join("icon-catalog.json")
}

fn cards(all: &Value) -> Vec<Card> {
    let all = all.as_array().into_iter().flatten();
    let mut found: Vec<_> = all
        .map(|item| {
            let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
            Card {
                key: text("key"),
                name: text("name"),
                detail: text("detail"),
                from: text("from"),
                url: text("url"),
                page: text("page"),
                downloads: item["downloads"].as_u64().unwrap_or(0),
            }
        })
        .collect();
    found.sort_by_key(|card| std::cmp::Reverse(card.downloads));
    found.insert(
        0,
        Card {
            key: icons::NERD.into(),
            name: "Nerd Font".into(),
            detail: "Icons of the Nerd Fonts, drawn by EditAR".into(),
            from: "Nerd Fonts".into(),
            page: "https://www.nerdfonts.com".into(),
            ..Card::default()
        },
    );
    found
}

fn safe(name: &str) -> bool {
    let fine = |one: char| one.is_ascii_alphanumeric() || "-_.".contains(one);
    !name.is_empty() && !name.starts_with('.') && name.chars().all(fine)
}

fn ask(url: &str) -> Result<Value, String> {
    let file = settings::cache_dir().join("icon-answer.json");
    store::download(url, &file)?;
    let text = std::fs::read_to_string(&file).map_err(|error| error.to_string());
    std::fs::remove_file(&file).ok();
    serde_json::from_str(&text?).map_err(|error| error.to_string())
}

fn open_vsx() -> Result<Vec<Value>, String> {
    let mut found = Vec::new();
    for page in 0..5 {
        let offset = page * 100;
        let answer = ask(&format!(
            "https://open-vsx.org/api/-/search?query=icon&category=Themes&size=100&offset={offset}&sortBy=downloadCount&sortOrder=desc"
        ))?;
        let all = answer["extensions"].as_array().cloned().unwrap_or_default();
        found.extend(all.iter().filter_map(|item| {
            let text = |key: &str| item[key].as_str().unwrap_or_default();
            let (space, id) = (text("namespace"), text("name"));
            let (name, about) = (text("displayName"), text("description"));
            let name = if name.is_empty() { id } else { name };
            let title = format!("{id} {name}").to_lowercase();
            let words = about.to_lowercase();
            let wanted = title.contains("icon") || ["icon theme", "file icon", "icon pack"].iter().any(|one| words.contains(one));
            let url = item["files"]["download"].as_str()?;
            let fine = safe(space) && safe(id) && url.starts_with("https://open-vsx.org/");
            (wanted && fine && !title.contains("product")).then(|| json!({
                "key": format!("{space}.{id}"), "name": name, "detail": format!("{space} · {about}"), "from": "Open VSX",
                "url": url, "page": format!("https://open-vsx.org/extension/{space}/{id}"), "downloads": item["downloadCount"],
            }))
        }));
        if all.len() < 100 {
            break;
        }
    }
    Ok(found)
}

fn zed() -> Result<Vec<Value>, String> {
    let answer = ask("https://api.zed.dev/extensions?max_schema_version=1&provides=icon-themes")?;
    let all = answer["data"].as_array().cloned().unwrap_or_default();
    let found = all.iter().filter_map(|item| {
        let id = item["id"].as_str().filter(|id| safe(id))?;
        let author = item["authors"][0].as_str().unwrap_or_default();
        let author = author.split('<').next().unwrap_or_default().trim();
        let page = item["repository"].as_str().filter(|page| page.starts_with("https://"));
        Some(json!({
            "key": format!("zed.{id}"), "name": item["name"], "from": "Zed",
            "detail": format!("{author} · {}", item["description"].as_str().unwrap_or_default()),
            "url": format!("https://api.zed.dev/extensions/{id}/download?min_schema_version=0&max_schema_version=1"),
            "page": page, "downloads": item["download_count"],
        }))
    });
    Ok(found.collect())
}

fn download() -> Result<Value, String> {
    std::fs::create_dir_all(settings::cache_dir()).map_err(|error| error.to_string())?;
    let (first, second) = (open_vsx(), zed());
    let all = match (first, second) {
        (Err(error), Err(_)) => return Err(error),
        (first, second) => [first.unwrap_or_default(), second.unwrap_or_default()].concat(),
    };
    let all = json!(all);
    std::fs::remove_dir_all(settings::cache_dir().join("icon-packs")).ok();
    settings::write_json(&catalog_file(), &all).ok();
    Ok(all)
}

fn prepare(card: &Card) -> Result<String, String> {
    if card.from.is_empty() {
        return Ok(card.key.clone());
    }
    let to = settings::cache_dir().join("icon-packs").join(&card.key);
    let place = |to: &Path| {
        let inner = to.join("extension");
        let inner = if inner.is_dir() { inner } else { to.into() };
        inner.to_string_lossy().into_owned()
    };
    if !to.is_dir() {
        let fresh = to.with_file_name(format!(".{}", card.key));
        std::fs::remove_dir_all(&fresh).ok();
        std::fs::create_dir_all(&fresh).map_err(|error| error.to_string())?;
        let work = || {
            if card.key == icons::NERD {
                return icons::make_nerd(&fresh);
            }
            let end = if card.from == "Zed" { "tar.gz" } else { "vsix" };
            let archive = to.with_file_name(format!(".{}.{end}", card.key));
            let done = store::download(&card.url, &archive);
            let done = done.and_then(|_| icons::unpack(&archive, &fresh).map(|_| ()));
            std::fs::remove_file(&archive).ok();
            done
        };
        let done =
            work().and_then(|_| std::fs::rename(&fresh, &to).map_err(|error| error.to_string()));
        std::fs::remove_dir_all(&fresh).ok();
        done?;
    }
    Ok(place(&to))
}

fn look(card: &Card) -> Look {
    let place = match prepare(card) {
        Ok(place) => place,
        Err(error) => return Look::Failed(error.into()),
    };
    let Some(pack) = icons::read(&place) else {
        return Look::Nothing;
    };
    let found = SAMPLE.map(|name| {
        let ix = match name.strip_suffix('/') {
            Some(name) => pack.folder(name, name == "src"),
            None => pack.file(name),
        };
        pack.paths.get(ix?).cloned()
    });
    if found.iter().all(Option::is_none) {
        return Look::Nothing;
    }
    Look::Ready(place, Arc::new(found.into()))
}

impl IconsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search icon packs")
                .icon(IconName::Search)
                .compact()
        });
        let kept = std::fs::read_to_string(catalog_file()).ok();
        let kept = kept.and_then(|text| serde_json::from_str(&text).ok());
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _, cx| cx.notify()),
            cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
        ];
        Self {
            catalog: false,
            from: 0,
            search,
            status: kept.is_some().then_some(Ok(())),
            cards: Rc::new(kept.map(|kept| cards(&kept)).unwrap_or_default()),
            looks: HashMap::new(),
            queue: Vec::new(),
            busy: 0,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn browse(&mut self, cx: &mut Context<Self>) {
        self.catalog = true;
        let age = std::fs::metadata(catalog_file()).and_then(|about| about.modified());
        let age = age.ok().and_then(|when| when.elapsed().ok());
        if self.cards.is_empty() || age.is_none_or(|age| age.as_secs() > 7 * 86400) {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        cx.notify();
        let work = git::query(cx, download);
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| {
                this.status = Some(match done {
                    Ok(all) => {
                        for card in this.queue.drain(..) {
                            this.looks.remove(&card.key);
                        }
                        this.looks.retain(|_, look| matches!(look, Look::Waiting));
                        this.cards = Rc::new(cards(&all));
                        Ok(())
                    }
                    Err(error) => Err(error.into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn want(&mut self, card: &Card, cx: &mut Context<Self>) {
        if self.looks.contains_key(&card.key) {
            return;
        }
        self.looks.insert(card.key.clone(), Look::Waiting);
        self.queue.push(card.clone());
        if self.queue.len() > WAITING {
            let dropped = self.queue.remove(0);
            self.looks.remove(&dropped.key);
        }
        self.work(cx);
    }

    fn work(&mut self, cx: &mut Context<Self>) {
        while self.busy < AT_ONCE
            && let Some(card) = self.queue.pop()
        {
            self.busy += 1;
            let key = card.key.clone();
            let work = git::query(cx, move || look(&card));
            cx.spawn(async move |this, cx| {
                let look = work.await;
                this.update(cx, |this, cx| {
                    this.busy -= 1;
                    this.looks.insert(key, look);
                    this.work(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn listed(&self, cx: &App) -> Vec<Card> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let all = if self.catalog {
            self.cards.to_vec()
        } else {
            let own = icons::place();
            let mine = icons::installed().into_iter().map(|(name, key)| {
                let ours = Path::new(&key).starts_with(&own);
                let detail = if ours {
                    "Installed"
                } else {
                    "From another editor"
                };
                Card {
                    key,
                    name,
                    detail: detail.into(),
                    ..Card::default()
                }
            });
            let usual = Card {
                name: "EditAR".into(),
                detail: "The usual icons".into(),
                ..Card::default()
            };
            let mut mine: Vec<_> = mine.collect();
            mine.sort_by_key(|card| card.detail != "Installed");
            std::iter::once(usual).chain(mine).collect()
        };
        let from = ["", "Open VSX", "Zed", "Nerd Fonts"][if self.catalog { self.from } else { 0 }];
        all.into_iter()
            .filter(|card| from.is_empty() || card.from == from)
            .filter(|card| !matches!(self.looks.get(&card.key), Some(Look::Nothing)))
            .filter(|card| {
                let text = format!("{} {}", card.name, card.detail).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .collect()
    }

    fn choose(&mut self, card: &Card, window: &mut Window, cx: &mut Context<Self>) {
        if card.from.is_empty() {
            return settings::set("icon_pack", json!(card.key), cx);
        }
        match self.looks.get(&card.key) {
            Some(Look::Ready(place, _)) => {
                let (place, key) = (PathBuf::from(place), card.key.clone());
                self.keep(move || icons::keep(&place, &key), window, cx);
            }
            Some(Look::Failed(_)) => {
                self.looks.remove(&card.key);
                cx.notify();
            }
            _ => {}
        }
    }

    fn keep(
        &mut self,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let work = git::query(cx, work);
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| match done {
                Ok(place) => {
                    this.looks.remove(&place);
                    settings::set("icon_pack", json!(place), cx);
                }
                Err(error) => act(window, cx, |workspace, _, cx| {
                    workspace.toast(error, true, cx)
                }),
            })
            .ok();
        })
        .detach();
    }

    fn import(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.keep(move || icons::import(&path), window, cx);
                this.catalog = false;
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, key: &str, cx: &mut Context<Self>) {
        let (folder, _) = icons::split(key);
        if folder.parent() != Some(&icons::place()) {
            return;
        }
        if icons::split(&settings::text("icon_pack", cx)).0 == folder {
            settings::set("icon_pack", json!(""), cx);
        }
        std::fs::remove_dir_all(folder).ok();
        icons::forget();
        cx.notify();
    }

    fn render_sample(&self, card: &Card, cx: &App) -> Div {
        let colors = cx.theme().colors;
        let base = v_flex()
            .w_full()
            .h(rems_from_px(150.))
            .overflow_hidden()
            .rounded_t_md()
            .bg(colors.editor);
        let look = self.looks.get(&card.key);
        let paths = match look {
            _ if card.key.is_empty() => None,
            Some(Look::Ready(_, paths)) => Some(paths.clone()),
            _ => {
                let text = match look {
                    Some(Look::Failed(_)) => "Could not download. Click to try again.",
                    _ => "Loading its icons…",
                };
                return base.items_center().justify_center().child(
                    Label::new(text)
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                );
            }
        };
        let line = |ix: usize| {
            let name = SAMPLE[ix];
            let size = rems_from_px(16.);
            let icon = match paths.as_ref().map(|paths| paths[ix].clone()) {
                Some(Some(path)) => img(path).size(size).flex_none().into_any_element(),
                _ => {
                    let (icon, color) = match name {
                        "src/" => (IconName::FolderOpen, Color::Muted),
                        "tests/" => (IconName::Folder, Color::Muted),
                        _ => explorer::usual_icon(name),
                    };
                    Icon::new(icon)
                        .size(IconSize::Small)
                        .color(color)
                        .into_any_element()
                }
            };
            h_flex()
                .h(rems_from_px(22.))
                .gap_1p5()
                .child(icon)
                .child(Label::new(name.trim_end_matches('/')).size(LabelSize::XSmall))
        };
        let half = SAMPLE.len() / 2;
        base.child(
            h_flex()
                .w_full()
                .px_3()
                .py_2()
                .gap_2()
                .items_start()
                .children(
                    [0..half, half..SAMPLE.len()]
                        .map(|range| v_flex().flex_1().min_w_0().children(range.map(line))),
                ),
        )
    }

    fn render_card(&mut self, ix: usize, card: Card, cx: &mut Context<Self>) -> AnyElement {
        if !card.key.is_empty() {
            self.want(&card, cx);
        }
        let colors = cx.theme().colors;
        let now = settings::text("icon_pack", cx);
        let current = if card.from.is_empty() {
            now == card.key
        } else {
            icons::split(&now).0 == icons::place().join(&card.key)
        };
        let ours = card.from.is_empty() && Path::new(&card.key).starts_with(icons::place());
        let (picked, removed) = (card.clone(), card.key.clone());
        let weak = cx.entity().downgrade();
        let group = SharedString::from(format!("icons-{ix}"));
        let page = Some(card.page.clone()).filter(|page| !page.is_empty());
        let failed = match self.looks.get(&card.key) {
            Some(Look::Failed(error)) => Some(error.clone()),
            _ => None,
        };
        let edge = if current {
            colors.accent
        } else {
            colors.border
        };
        v_flex()
            .id(("icons", ix))
            .group(group.clone())
            .flex_1()
            .min_w_0()
            .rounded_lg()
            .border_2()
            .border_color(if current {
                colors.accent
            } else {
                colors.border_variant
            })
            .bg(colors.surface)
            .cursor_pointer()
            .hover(move |style| style.border_color(edge))
            .child(self.render_sample(&card, cx))
            .child(
                h_flex()
                    .w_full()
                    .px_2p5()
                    .py_2()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_1p5()
                                    .child(
                                        div().min_w_0().child(
                                            Label::new(card.name.clone()).medium().truncate(),
                                        ),
                                    )
                                    .when(card.downloads > 0, |this| {
                                        this.child(
                                            h_flex()
                                                .flex_none()
                                                .gap_0p5()
                                                .child(
                                                    Icon::new(IconName::Download)
                                                        .size(IconSize::XSmall),
                                                )
                                                .child(
                                                    Label::new(store::short_count(card.downloads))
                                                        .size(LabelSize::XSmall)
                                                        .color(Color::Muted),
                                                ),
                                        )
                                    })
                                    .when(!card.from.is_empty(), |this| {
                                        this.child(
                                            div().flex_none().child(
                                                Label::new(card.from.clone())
                                                    .size(LabelSize::XSmall)
                                                    .color(Color::Info),
                                            ),
                                        )
                                    }),
                            )
                            .child(
                                Label::new(failed.unwrap_or(card.detail.clone().into()))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                    )
                    .children(page.map(|page| {
                        div()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(
                                IconButton::new(("icons-page", ix), IconName::ExternalLink)
                                    .size(ButtonSize::Compact)
                                    .tooltip(page.trim_start_matches("https://").to_string())
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        crate::os::browse(&page, cx);
                                    }),
                            )
                    }))
                    .when(current, |this| {
                        this.child(
                            Icon::new(IconName::CheckCircle)
                                .size(IconSize::Small)
                                .color(Color::Accent),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.choose(&picked, window, cx)))
            .when(ours, |this| {
                this.context_menu(move |menu, _, _| {
                    let (weak, folder, key) = (
                        weak.clone(),
                        icons::split(&removed).0.to_path_buf(),
                        removed.clone(),
                    );
                    menu.entry(
                        "Open its folder",
                        Some(IconName::FolderOpen),
                        move |_, _| crate::os::reveal(&folder),
                    )
                    .item(
                        ContextMenuItem::new("Delete")
                            .icon(IconName::Trash)
                            .danger()
                            .on_click(move |_, cx| {
                                weak.update(cx, |this, cx| this.remove(&key, cx)).ok();
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn render_changed(&self, cx: &App) -> Option<Div> {
        let all = settings::get("own_icons", cx);
        let all = all.as_object().filter(|all| !all.is_empty())?;
        let colors = cx.theme().colors;
        Some(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_2()
                .child(
                    Label::new("Icons you changed")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .children(all.iter().enumerate().filter_map(|(ix, (name, path))| {
                    let (icon, own) = (ui::own_icon(path.as_str()?)?, name.clone());
                    Some(
                        h_flex()
                            .pl_2()
                            .gap_1p5()
                            .rounded_md()
                            .bg(colors.surface)
                            .child(Icon::new(icon).size(IconSize::Small))
                            .child(Label::new(name.clone()).size(LabelSize::Small))
                            .child(
                                IconButton::new(("icon-back", ix), IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Back to the usual icon")
                                    .on_click(move |_, _, cx| icons::set_changed(&own, None, cx)),
                            ),
                    )
                })),
        )
    }
}

impl Render for IconsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let found = Rc::new(self.listed(cx));
        let width = window.viewport_size().width / window.rem_size() * 16.;
        let columns = (((width - 420.) / 250.) as usize).clamp(1, 5);
        let lines = found.len().div_ceil(columns);
        let empty = match &self.status {
            None if self.catalog => Some((
                "Loading the catalog…",
                "Icon packs from Open VSX and Zed.".to_string(),
            )),
            Some(Err(error)) if self.catalog && self.cards.is_empty() => {
                Some(("The catalog could not be downloaded", error.to_string()))
            }
            _ if found.is_empty() => {
                Some(("No matching packs", "Try another name or filter.".into()))
            }
            _ => None,
        };
        let count = if self.catalog && empty.is_none() {
            format!(
                "{} packs · only pictures, a pack cannot run code",
                found.len()
            )
        } else {
            String::new()
        };
        div().size_full().bg(colors.editor).child(
            v_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_none()
                        .w_full()
                        .px_6()
                        .pt_5()
                        .pb_3()
                        .gap_4()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(Icon::new(IconName::Palette).color(Color::Accent))
                                .child(Label::new("File icons").size(LabelSize::Title).semibold())
                                .child(div().flex_1())
                                .child(Button::new("icons-folder", "Use a folder…").icon(IconName::FolderOpen).tooltip("Pictures named rust.svg, php.png, folder.svg or folder-src.svg").on_click(cx.listener(|this, _, window, cx| this.import(true, window, cx))))
                                .child(Button::new("icons-import", "Import…").icon(IconName::Upload).tooltip("A pack of VS Code (.vsix) or of Zed (.tar.gz)").on_click(cx.listener(|this, _, window, cx| this.import(false, window, cx)))),
                        )
                        .children(self.render_changed(cx))
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    SegmentedControl::new("icons-show")
                                        .option("Yours", None)
                                        .option("Catalog", None)
                                        .selected(self.catalog as usize)
                                        .size(ButtonSize::Compact)
                                        .on_select(cx.processor(|this, ix: usize, _, cx| if ix == 1 { this.browse(cx) } else {
                                            this.catalog = false;
                                            cx.notify()
                                        })),
                                )
                                .when(self.catalog, |this| {
                                    this.child(
                                        SegmentedControl::new("icons-from")
                                            .option("All", None)
                                            .option("Open VSX", None)
                                            .option("Zed", None)
                                            .option("Nerd Fonts", None)
                                            .selected(self.from)
                                            .size(ButtonSize::Compact)
                                            .on_select(cx.processor(|this, ix: usize, _, cx| {
                                                this.from = ix;
                                                cx.notify()
                                            })),
                                    )
                                })
                                .child(div().w(rems_from_px(240.)).child(self.search.clone()))
                                .child(Label::new(count).size(LabelSize::XSmall).color(Color::Placeholder))
                                .when(self.catalog, |this| {
                                    this.child(IconButton::new("icons-refresh", IconName::Refresh).size(ButtonSize::Compact).tooltip("Download the catalog again").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                                }),
                        ),
                )
                .child(match empty {
                    Some((title, detail)) => div().flex_1().child(EmptyState::new(IconName::Palette, title, detail)).into_any_element(),
                    None => div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            uniform_list(
                                "icon-cards",
                                lines,
                                cx.processor(move |this, range: Range<usize>, _, cx| {
                                    range
                                        .map(|line| {
                                            let cards = (0..columns).map(|column| {
                                                let ix = line * columns + column;
                                                match found.get(ix) {
                                                    Some(card) => this.render_card(ix, card.clone(), cx),
                                                    None => div().flex_1().into_any_element(),
                                                }
                                            });
                                            h_flex().w_full().px_6().pb_4().gap_4().items_start().children(cards.collect::<Vec<_>>())
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                        )
                        .child(Scrollbar::new("icons-scroll", self.scroll.0.borrow().base_handle.clone()))
                        .into_any_element(),
                }),
        )
    }
}
