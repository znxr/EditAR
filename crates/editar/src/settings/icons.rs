use std::{
    collections::HashMap,
    fmt::Write,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    sync::RwLock,
};

use flate2::read::ZlibDecoder;
use gpui::PathPromptOptions;
use serde_json::{Map, Value, json};
use ttf_parser::{Face, OutlineBuilder};
use ui::prelude::*;

use crate::{
    editor::syntax::Lang,
    git,
    language::store,
    os,
    palette::Item as Entry,
    settings,
    settings::themes::strip_comments,
    workspace::{Workspace, act},
};

const GROUPS: [(&str, &str); 20] = [
    ("image", "png jpg jpeg gif webp svg ico avif bmp"),
    ("audio", "mp3 wav flac ogg m4a"),
    ("video", "mp4 mkv mov webm avi"),
    ("archive", "zip gz tar tgz 7z rar xz"),
    ("vcs", ".gitignore .gitattributes .gitmodules .gitkeep"),
    ("git", ".gitignore .gitattributes .gitmodules .gitkeep"),
    ("terminal", "sh bash zsh fish ps1 bat"),
    ("storage", "db sqlite sqlite3 sql csv"),
    ("database", "db sqlite sqlite3 sql"),
    ("settings", "ini conf cfg env editorconfig"),
    ("document", "txt pdf doc docx odt"),
    ("docker", "dockerfile dockerignore compose.yml compose.yaml"),
    ("lock", "lock"),
    ("font", "ttf otf woff woff2"),
    ("react", "tsx jsx"),
    ("sass", "scss sass"),
    ("template", "html hbs ejs twig"),
    ("node", "package.json"),
    ("markdown", "md mdx"),
    ("code", "json xml html"),
];
const PICTURES: [&str; 5] = ["svg", "png", "webp", "jpg", "ico"];
pub const NERD: &str = "nerd-font";

type Names = HashMap<String, u16>;

#[derive(Default)]
pub struct Pack {
    place: String,
    names: Names,
    ends: Names,
    languages: Names,
    folders: Names,
    open: Names,
    usual: [Option<u16>; 3],
    pub paths: Vec<PathBuf>,
    icons: Vec<Option<IconName>>,
}

static PACK: RwLock<Option<Pack>> = RwLock::new(None);
static CHANGED: RwLock<Vec<(String, IconName)>> = RwLock::new(Vec::new());
static FOUND: RwLock<Option<Vec<(String, String)>>> = RwLock::new(None);

fn open_json(file: &Path) -> Option<Value> {
    serde_json::from_str(&strip_comments(&std::fs::read_to_string(file).ok()?)).ok()
}

fn picture(path: &Path) -> bool {
    path.extension()
        .is_some_and(|end| PICTURES.iter().any(|one| end.eq_ignore_ascii_case(one)))
}

fn pictures(folder: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> = all
        .map(|entry| entry.path())
        .filter(|path| picture(path))
        .collect();
    all.sort();
    all
}

fn sources(folder: &Path) -> Vec<(String, Value, PathBuf)> {
    if let Some(value) = open_json(&folder.join("package.json")) {
        let words = open_json(&folder.join("package.nls.json")).unwrap_or_default();
        let themes = value["contributes"]["iconThemes"].as_array();
        let themes = themes.into_iter().flatten().filter_map(|theme| {
            let label = theme["label"].as_str().or(theme["id"].as_str())?;
            let label = words[label.trim_matches('%')].as_str().unwrap_or(label);
            let path = theme["path"].as_str()?.trim_start_matches("./");
            let file = folder.join(path);
            Some((
                label.to_string(),
                Value::Null,
                os::real(&file)
                    .or_else(|_| os::real(&folder.join(path.replace(".modified", ""))))
                    .ok()
                    .filter(|file| file.starts_with(folder))?,
            ))
        });
        return themes.collect();
    }
    let files = std::fs::read_dir(folder.join("icon_themes"));
    let mut files: Vec<_> = files
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let zed = files.iter().filter_map(|file| open_json(file));
    let zed = zed.flat_map(|value| value["themes"].as_array().cloned().unwrap_or_default());
    let mut found: Vec<_> = zed
        .filter_map(|theme| {
            let label = theme["name"].as_str()?.to_string();
            Some((label, from_zed(&theme), folder.join("icon_themes")))
        })
        .collect();
    if found.is_empty() && !pictures(folder).is_empty() {
        let label = folder.file_name().unwrap_or_default().to_string_lossy();
        found.push((label.into_owned(), from_pictures(folder), folder.into()));
    }
    found
}

fn by_group(theme: &mut Value) {
    let keys: Vec<_> = theme["iconDefinitions"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key.clone())
        .collect();
    let mut add = |kind: &str, name: &str, key: &str| {
        let names = theme[kind].as_object_mut();
        if let Some(names) = names.filter(|names| !names.contains_key(name)) {
            names.insert(name.into(), json!(key));
        }
    };
    for key in &keys {
        for kind in ["fileNames", "fileExtensions", "languageIds"] {
            add(kind, key, key);
        }
    }
    for (key, names) in GROUPS {
        if keys.iter().any(|known| known == key) {
            for name in names.split(' ') {
                add("fileNames", name, key);
                add("fileExtensions", name, key);
            }
        }
    }
}

fn from_zed(theme: &Value) -> Value {
    let mut icons = Map::new();
    for (key, icon) in theme["file_icons"].as_object().into_iter().flatten() {
        let path = icon["path"].as_str().unwrap_or_default();
        icons.insert(
            key.clone(),
            json!({"iconPath": format!("../{}", path.trim_start_matches("./"))}),
        );
    }
    let mut side = |folder: &Value, side: &str| {
        let path = folder[side].as_str()?.trim_start_matches("./");
        let key = format!("/{path}");
        icons.insert(key.clone(), json!({"iconPath": format!("../{path}")}));
        Some(key)
    };
    let usual = &theme["directory_icons"];
    let (folder, opened) = (side(usual, "collapsed"), side(usual, "expanded"));
    let (mut folders, mut open) = (Map::new(), Map::new());
    let named = theme["named_directory_icons"].as_object();
    for (name, both) in named.into_iter().flatten() {
        folders.insert(name.clone(), json!(side(both, "collapsed")));
        open.insert(name.clone(), json!(side(both, "expanded")));
    }
    let names = |key: &str| match &theme[key] {
        Value::Object(names) => json!(names),
        _ => json!({}),
    };
    let mut made = json!({
        "iconDefinitions": icons, "file": "default", "folder": folder, "folderExpanded": opened,
        "folderNames": folders, "folderNamesExpanded": open, "languageIds": {},
        "fileNames": names("file_stems"), "fileExtensions": names("file_suffixes"),
    });
    by_group(&mut made);
    made
}

fn from_pictures(folder: &Path) -> Value {
    let mut made = json!({
        "iconDefinitions": {}, "file": "file", "folder": "folder", "folderExpanded": "folder-open",
        "folderNames": {}, "folderNamesExpanded": {}, "languageIds": {}, "fileNames": {}, "fileExtensions": {},
    });
    let mut folders = Vec::new();
    for path in pictures(folder) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let stem = stem.to_lowercase().replace("default_", "");
        let stem = stem
            .replace("file_type_", "")
            .replace("folder_type_", "folder-");
        let stem = match stem.strip_prefix("folder") {
            Some(rest) => {
                let rest = rest.replace("_opened", "-open").replace("_open", "-open");
                format!("folder{}", rest.replacen('_', "-", 1))
            }
            None => stem,
        };
        let icon = json!({"iconPath": path.file_name().unwrap_or_default().to_string_lossy()});
        if stem.starts_with("folder") {
            folders.push((stem, icon));
        } else {
            made["iconDefinitions"][stem] = icon;
        }
    }
    by_group(&mut made);
    for (stem, icon) in folders {
        if let Some(name) = stem.strip_prefix("folder-") {
            match name.strip_suffix("-open") {
                Some(name) => made["folderNamesExpanded"][name] = json!(stem),
                None => made["folderNames"][name] = json!(stem),
            }
        }
        made["iconDefinitions"][stem] = icon;
    }
    made
}

fn open_woff(data: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let count = u16::from_be_bytes(data.get(12..14)?.try_into().ok()?);
    let mut font = data.get(4..8)?.to_vec();
    font.extend(count.to_be_bytes());
    font.extend([0; 6]);
    let mut body = Vec::new();
    let start = 12 + 16 * usize::from(count);
    for ix in 0..usize::from(count) {
        let at = 44 + 20 * ix;
        let (offset, packed, size) = (number(at + 4)?, number(at + 8)?, number(at + 12)?);
        let from = data.get(offset as usize..)?.get(..packed as usize)?;
        font.extend(data.get(at..at + 4)?);
        font.extend(data.get(at + 16..at + 20)?);
        font.extend(u32::try_from(start + body.len()).ok()?.to_be_bytes());
        font.extend(size.to_be_bytes());
        if packed < size {
            let size = u64::from(size.min(1 << 24));
            ZlibDecoder::new(from)
                .take(size)
                .read_to_end(&mut body)
                .ok()?;
        } else {
            body.extend(from);
        }
        body.resize(body.len().next_multiple_of(4), 0);
    }
    font.extend(body);
    Some(font)
}

struct Outline(String);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        write!(self.0, "M{x} {y}").ok();
    }
    fn line_to(&mut self, x: f32, y: f32) {
        write!(self.0, "L{x} {y}").ok();
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        write!(self.0, "Q{a} {b} {x} {y}").ok();
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        write!(self.0, "C{a} {b} {c} {d} {x} {y}").ok();
    }
    fn close(&mut self) {
        self.0.push('Z');
    }
}

fn draw(face: &Face, spec: &Value) -> Option<String> {
    let text = spec["fontCharacter"].as_str()?;
    let letter = match text.strip_prefix('\\') {
        Some(code) => char::from_u32(u32::from_str_radix(code, 16).ok()?)?,
        None => text.chars().next()?,
    };
    let mut line = Outline(String::new());
    let area = face.outline_glyph(face.glyph_index(letter)?, &mut line)?;
    let side = f32::from(area.width().max(area.height())) * 1.06;
    let middle = |a: i16, b: i16| (f32::from(a) + f32::from(b)) / 2.;
    let left = middle(area.x_min, area.x_max) - side / 2.;
    let top = -middle(area.y_min, area.y_max) - side / 2.;
    let color = spec["fontColor"].as_str().unwrap_or_default();
    let known = color
        .strip_prefix('#')
        .is_some_and(|hex| hex.chars().all(|one| one.is_ascii_hexdigit()));
    let color = if known { color } else { "#8b98a9" };
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="{left} {top} {side} {side}"><path transform="scale(1 -1)" fill="{color}" d="{}"/></svg>"#,
        line.0
    ))
}

fn glyphs(folder: &Path, file: &Path, value: &Value) -> HashMap<String, PathBuf> {
    let mut mark = DefaultHasher::new();
    let changed = std::fs::metadata(file).and_then(|about| about.modified());
    (file, changed.ok()).hash(&mut mark);
    let to = settings::cache_dir().join(format!("glyphs/{:x}", mark.finish()));
    let specs = value["iconDefinitions"].as_object().into_iter().flatten();
    let specs = specs
        .enumerate()
        .filter(|(_, (_, spec))| spec["fontCharacter"].is_string());
    let specs: Vec<_> = specs
        .map(|(ix, (id, spec))| {
            let name = id.replace(|one: char| !one.is_ascii_alphanumeric(), " ");
            (id, spec, to.join(format!("{}.{ix}.svg", name.trim())))
        })
        .collect();
    if !specs.is_empty() && !to.exists() {
        std::fs::create_dir_all(&to).ok();
        for (ix, font) in value["fonts"].as_array().into_iter().flatten().enumerate() {
            let data = font["src"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|src| {
                    let path = os::real(&file.parent()?.join(src["path"].as_str()?)).ok()?;
                    let data = std::fs::read(path.starts_with(folder).then_some(path)?).ok()?;
                    match data.get(..4)? {
                        b"wOFF" => open_woff(&data),
                        b"wOF2" => None,
                        _ => Some(data),
                    }
                });
            let Some(face) = data.as_ref().and_then(|data| Face::parse(data, 0).ok()) else {
                continue;
            };
            for (_, spec, path) in &specs {
                let mine = match spec["fontId"].as_str() {
                    Some(id) => font["id"] == id,
                    None => ix == 0,
                };
                if let Some(text) = mine.then(|| draw(&face, spec)).flatten() {
                    std::fs::write(path, text).ok();
                }
            }
        }
    }
    let made = specs.into_iter().filter(|(_, _, path)| path.is_file());
    made.map(|(id, _, path)| (id.clone(), path)).collect()
}

pub fn split(place: &str) -> (&Path, usize) {
    let parts = place.rsplit_once('#');
    let parts = parts.and_then(|(path, ix)| Some((Path::new(path), ix.parse().ok()?)));
    parts.unwrap_or((Path::new(place), 0))
}

pub fn read(place: &str) -> Option<Pack> {
    let (folder, ix) = split(place);
    let folder = os::real(folder).ok()?;
    let (_, value, file) = sources(&folder).into_iter().nth(ix)?;
    let (value, base) = if value.is_null() {
        (open_json(&file)?, file.parent()?.to_path_buf())
    } else {
        (value, file.clone())
    };
    let drawn = glyphs(&folder, &file, &value);
    let mut paths = Vec::new();
    let mut known: HashMap<&str, u16> = HashMap::new();
    for (id, spec) in value["iconDefinitions"].as_object()? {
        let path = match spec["iconPath"].as_str() {
            Some(path) => os::real(&base.join(path))
                .ok()
                .filter(|path| path.starts_with(&folder) && picture(path)),
            None => drawn.get(id).cloned(),
        };
        if let Some(path) = path {
            known.insert(id, u16::try_from(paths.len()).ok()?);
            paths.push(path);
        }
    }
    let names = |key: &str| -> Names {
        let all = value[key].as_object().into_iter().flatten();
        all.filter_map(|(name, id)| Some((name.to_lowercase(), *known.get(id.as_str()?)?)))
            .collect()
    };
    let usual =
        ["file", "folder", "folderExpanded"].map(|key| known.get(value[key].as_str()?).copied());
    let pack = Pack {
        place: place.into(),
        names: names("fileNames"),
        ends: names("fileExtensions"),
        languages: names("languageIds"),
        folders: names("folderNames"),
        open: names("folderNamesExpanded"),
        usual,
        icons: Vec::new(),
        paths,
    };
    (!pack.paths.is_empty()).then_some(pack)
}

fn endings(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('.').map(|(at, _)| &name[at + 1..])
}

impl Pack {
    pub fn file(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        let ends = || endings(&lower).find_map(|end| self.ends.get(end));
        let language = || self.languages.get(Lang::for_path(Path::new(name)).id);
        let found = self.names.get(&lower).or_else(ends).or_else(language);
        found.copied().or(self.usual[0]).map(usize::from)
    }

    pub fn folder(&self, name: &str, open: bool) -> Option<usize> {
        let names = if open { &self.open } else { &self.folders };
        let found = names.get(&name.to_lowercase()).copied();
        let usual = if open { self.usual[2] } else { None };
        found.or(usual).or(self.usual[1]).map(usize::from)
    }
}

pub fn load(place: &str, changed: &Value) {
    let changed = changed.as_object().into_iter().flatten();
    let changed = changed
        .filter_map(|(name, path)| Some((name.to_lowercase(), ui::own_icon(path.as_str()?)?)));
    if let Ok(mut held) = CHANGED.write() {
        *held = changed.collect();
    }
    let same = PACK.read().is_ok_and(|pack| match &*pack {
        Some(pack) => pack.place == place,
        None => place.is_empty(),
    });
    if same {
        return;
    }
    let pack = (!place.is_empty()).then(|| {
        let mut pack = read(place).unwrap_or_default();
        pack.place = place.into();
        pack.icons = pack.paths.iter().map(ui::own_icon).collect();
        pack
    });
    if let Ok(mut held) = PACK.write() {
        *held = pack;
    }
}

fn changed(name: &str) -> Option<IconName> {
    let held = CHANGED.read().ok()?;
    let found = held.iter().find(|(known, _)| known == name);
    found.map(|(_, icon)| *icon)
}

pub fn file(name: &str) -> Option<IconName> {
    let lower = name.to_lowercase();
    let own = changed(&lower);
    let own = own.or_else(|| endings(&lower).find_map(|end| changed(&format!("*.{end}"))));
    own.or_else(|| {
        let held = PACK.read().ok()?;
        let pack = held.as_ref()?;
        *pack.icons.get(pack.file(name)?)?
    })
}

pub fn folder(name: &str, open: bool) -> Option<IconName> {
    changed(&format!("{}/", name.to_lowercase())).or_else(|| {
        let held = PACK.read().ok()?;
        let pack = held.as_ref()?;
        *pack.icons.get(pack.folder(name, open)?)?
    })
}

pub fn place() -> PathBuf {
    settings::data_dir().join("icons")
}

pub fn installed() -> Vec<(String, String)> {
    if let Some(found) = FOUND.read().ok().and_then(|found| found.clone()) {
        return found;
    }
    let home = os::home();
    let editors = [".vscode", ".vscode-oss", ".cursor", ".windsurf"];
    let places = editors.map(|dot| home.join(dot).join("extensions"));
    let mut found: Vec<(String, String)> = Vec::new();
    for place in std::iter::once(place()).chain(places) {
        for entry in std::fs::read_dir(place).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(folder) = os::real(&entry.path()) else {
                continue;
            };
            for (ix, (label, ..)) in sources(&folder).into_iter().enumerate() {
                if !found.iter().any(|(known, _)| *known == label) {
                    let path = entry.path();
                    let path = path.to_string_lossy();
                    let end = if ix == 0 {
                        String::new()
                    } else {
                        format!("#{ix}")
                    };
                    found.push((label, format!("{path}{end}")));
                }
            }
        }
    }
    found.sort();
    if let Ok(mut held) = FOUND.write() {
        *held = Some(found.clone());
    }
    found
}

pub fn forget() {
    if let Ok(mut held) = FOUND.write() {
        *held = None;
    }
}

pub fn unpack(archive: &Path, to: &Path) -> Result<PathBuf, String> {
    std::fs::remove_dir_all(to).ok();
    std::fs::create_dir_all(to).map_err(|error| error.to_string())?;
    store::unpack(archive, to)?;
    let inner = to.join("extension");
    Ok(if inner.is_dir() { inner } else { to.into() })
}

pub fn keep(from: &Path, name: &str) -> Result<String, String> {
    let fail = |error: std::io::Error| error.to_string();
    let from = os::real(from).map_err(fail)?;
    let from_text = from.to_string_lossy();
    if read(&from_text).is_none() {
        return Err("No file icons that EditAR can show were found there".into());
    }
    let (fresh, to) = (place().join(format!(".{name}")), place().join(name));
    std::fs::remove_dir_all(&fresh).ok();
    std::fs::create_dir_all(place()).map_err(fail)?;
    let packed = from.join("package.json").is_file() || from.join("icon_themes").is_dir();
    let done = if packed {
        crate::explorer::copy_tree(&from, &fresh)
    } else {
        std::fs::create_dir_all(&fresh).and_then(|_| {
            pictures(&from).iter().try_for_each(|path| {
                std::fs::copy(path, fresh.join(path.file_name().unwrap_or_default())).map(|_| ())
            })
        })
    };
    let done = done.and_then(|_| {
        std::fs::remove_dir_all(&to).ok();
        std::fs::rename(&fresh, &to)
    });
    std::fs::remove_dir_all(&fresh).ok();
    forget();
    done.map_err(fail)?;
    Ok(to.to_string_lossy().into_owned())
}

pub fn import(path: &Path) -> Result<String, String> {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = name.trim_start_matches('.').trim_end_matches(".tar");
    if path.is_dir() {
        return keep(path, name);
    }
    let fresh = settings::cache_dir().join("icon-import");
    let done = unpack(path, &fresh).and_then(|folder| keep(&folder, name));
    std::fs::remove_dir_all(&fresh).ok();
    done
}

fn nerd_file() -> Option<PathBuf> {
    let home = os::home();
    let places = if cfg!(target_os = "macos") {
        vec![home.join("Library/Fonts"), "/Library/Fonts".into()]
    } else if cfg!(windows) {
        let own = home.join("AppData/Local/Microsoft/Windows/Fonts");
        vec![own, "C:/Windows/Fonts".into()]
    } else {
        vec![
            home.join(".local/share/fonts"),
            home.join(".fonts"),
            "/usr/share/fonts".into(),
        ]
    };
    let mut found: Vec<_> = places
        .into_iter()
        .filter(|place| place.is_dir())
        .flat_map(|place| ignore::WalkBuilder::new(place).build().flatten())
        .map(|entry| entry.into_path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.contains("NerdFont") && name.contains("-Regular.")
        })
        .collect();
    found.sort_by_key(|path| (!path.to_string_lossy().contains("Symbols"), path.clone()));
    found.into_iter().next()
}

pub fn make_nerd(to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|error| error.to_string())?;
    let font = match nerd_file() {
        Some(font) => font,
        None => {
            let archive = to.join("font.zip");
            let site = "https://github.com/ryanoasis/nerd-fonts/releases/latest/download";
            store::download(&format!("{site}/NerdFontsSymbolsOnly.zip"), &archive)?;
            store::unpack(&archive, to)?;
            to.join("SymbolsNerdFont-Regular.ttf")
        }
    };
    let icon =
        |code: &str, color: &str| json!({"fontCharacter": format!("\\{code}"), "fontColor": color});
    let mut icons = json!({"file": icon("f15b", "#8b98a9"), "folder": icon("f07b", "#6f9fd8"), "open": icon("f07c", "#6f9fd8")});
    let mut names = Map::new();
    for line in include_str!("nerd_icons.txt").lines() {
        let mut words = line.split(' ');
        let (Some(code), Some(color)) = (words.next(), words.next()) else {
            continue;
        };
        let words: Vec<_> = words.collect();
        icons[words[0]] = icon(code, &format!("#{color}"));
        names.extend(words.iter().map(|name| (name.to_string(), json!(words[0]))));
    }
    let theme = json!({
        "fonts": [{"id": "nerd", "src": [{"path": "font.ttf"}]}], "iconDefinitions": icons,
        "file": "file", "folder": "folder", "folderExpanded": "open", "fileNames": names, "fileExtensions": names,
    });
    let about =
        json!({"contributes": {"iconThemes": [{"label": "Nerd Font", "path": "theme.json"}]}});
    std::fs::copy(font, to.join("font.ttf"))
        .and_then(|_| std::fs::write(to.join("theme.json"), theme.to_string()))
        .and_then(|_| std::fs::write(to.join("package.json"), about.to_string()))
        .map_err(|error| error.to_string())
}

pub fn set_changed(name: &str, path: Option<&str>, cx: &mut App) {
    let mut all = settings::get("own_icons", cx);
    match (path, all.as_object_mut()) {
        (Some(path), Some(all)) => drop(all.insert(name.into(), json!(path))),
        (None, Some(all)) => drop(all.remove(name)),
        _ => all = json!({}),
    }
    settings::set("own_icons", all, cx);
}

fn change_to(name: &str, path: &Path, window: &mut Window, cx: &mut App) {
    let mut mark = DefaultHasher::new();
    path.hash(&mut mark);
    let end = path.extension().unwrap_or_default().to_string_lossy();
    let folder = settings::data_dir().join("own-icons");
    let to = folder.join(format!("{:x}.{end}", mark.finish()));
    let copied = if picture(path) {
        std::fs::create_dir_all(&folder).and_then(|_| std::fs::copy(path, &to))
    } else {
        Err(std::io::Error::other("Use an SVG, PNG, WebP, JPG or ICO"))
    };
    match copied {
        Ok(_) => set_changed(name, to.to_str(), cx),
        Err(error) => act(window, cx, move |workspace, _, cx| {
            workspace.toast(error.to_string(), true, cx)
        }),
    }
}

pub fn change(name: String, folder: bool, window: &mut Window, cx: &mut App) {
    act(window, cx, move |workspace, window, cx| {
        let lower = name.to_lowercase();
        let ends = endings(&lower)
            .filter(|end| !end.is_empty())
            .map(|end| (format!("*.{end}"), format!("Every file ending in .{end}")));
        let mut choices: Vec<_> = if folder {
            vec![(
                format!("{lower}/"),
                format!("Every folder called \u{201c}{name}\u{201d}"),
            )]
        } else {
            ends.collect()
        };
        choices.reverse();
        if !folder {
            choices.push((
                lower.clone(),
                format!("Only files called \u{201c}{name}\u{201d}"),
            ));
        }
        if choices.len() == 1 {
            return pick_icon(choices.remove(0).0, window, cx);
        }
        let entries = choices.into_iter().map(|(name, label)| {
            Entry::new(IconName::FileCode, label, "", move |_, window, cx| {
                pick_icon(name.clone(), window, cx)
            })
        });
        workspace.pick("Change the icon of…".into(), entries.collect(), window, cx);
    });
}

fn pick_icon(name: String, window: &mut Window, cx: &mut Context<Workspace>) {
    let now = settings::text("icon_pack", cx);
    let work = git::query(cx, move || {
        let all = installed().into_iter();
        let all = all.filter(|(_, place)| now.is_empty() || *place == now);
        let found = all.flat_map(|(label, place)| {
            let paths = read(&place).map(|pack| pack.paths).unwrap_or_default();
            paths.into_iter().map(move |path| (label.clone(), path))
        });
        let mut found: Vec<_> = found.collect();
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found.dedup_by(|a, b| a.1 == b.1);
        found
    });
    cx.spawn_in(window, async move |this, cx| {
        let found = work.await;
        this.update_in(cx, |this, window, cx| {
            let own = name.clone();
            let mut entries = vec![Entry::new(
                IconName::Upload,
                "Use a picture of yours…",
                "SVG, PNG, WebP, JPG or ICO",
                move |_, window, cx| choose_picture(own.clone(), window, cx),
            )];
            if settings::get("own_icons", cx)[&name].is_string() {
                let own = name.clone();
                entries.push(Entry::new(
                    IconName::Undo,
                    "Back to the usual icon",
                    "",
                    move |_, _, cx| set_changed(&own, None, cx),
                ));
            }
            entries.extend(found.into_iter().filter_map(|(pack, path)| {
                let label = path.file_stem()?.to_string_lossy();
                let label = label.trim_end_matches(|one: char| one.is_ascii_digit());
                let label = label.strip_suffix('.').map(str::to_string);
                let label = label.or_else(|| Some(path.file_stem()?.to_string_lossy().into()))?;
                let (icon, own) = (ui::own_icon(&path)?, name.clone());
                Some(Entry::new(icon, label, pack, move |_, window, cx| {
                    change_to(&own, &path, window, cx)
                }))
            }));
            this.pick(format!("Icon for {name}"), entries, window, cx);
        })
        .ok();
    })
    .detach();
}

fn choose_picture(name: String, window: &mut Window, cx: &mut Context<Workspace>) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn_in(window, async move |_, cx| {
        if let Ok(Ok(Some(paths))) = picked.await
            && let Some(path) = paths.first()
        {
            cx.update(|window, cx| change_to(&name, path, window, cx))
                .ok();
        }
    })
    .detach();
}

pub fn picker(cx: &App) -> AnyElement {
    let now = settings::text("icon_pack", cx);
    let found = installed();
    let label = found
        .iter()
        .find(|(_, place)| *place == now)
        .map_or("EditAR".to_string(), |(label, _)| label.clone());
    h_flex()
        .gap_2()
        .child(
            Select::new("icon_pack", label)
                .size(ButtonSize::Compact)
                .option(
                    SelectOption::new("EditAR")
                        .selected(now.is_empty())
                        .on_select(|_, cx| settings::set("icon_pack", json!(""), cx)),
                )
                .options(found.into_iter().map(|(label, place)| {
                    SelectOption::new(label)
                        .selected(place == now)
                        .on_select(move |_, cx| settings::set("icon_pack", json!(place), cx))
                })),
        )
        .child(
            Button::new("icons-more", "More icons")
                .icon(IconName::Palette)
                .size(ButtonSize::Compact)
                .on_click(|_, window, cx| {
                    act(window, cx, |workspace, window, cx| {
                        workspace.open_icons(true, window, cx)
                    })
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("editar-{name}-{}", std::process::id()));
        for (name, text) in files {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        folder
    }

    fn shown(pack: &Pack, name: &str) -> String {
        let path = &pack.paths[pack.file(name).unwrap()];
        path.file_stem().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn reads_a_pack() {
        let theme = r#"{"iconDefinitions":{"a":{"iconPath":"./i/a.svg"},"b":{"iconPath":"i/b.svg"},"c":{"iconPath":"/etc/passwd"}},"file":"a","fileExtensions":{"D.ts":"b","ts":"a","x":"c"}}"#;
        let about = r#"{"contributes":{"iconThemes":[{"label":"X","path":"./x.json"},{"label":"Y","path":"../y.json"}]}}"#;
        let folder = folder(
            "icons",
            &[
                ("i/a.svg", ""),
                ("i/b.svg", ""),
                ("package.json", about),
                ("x.json", theme),
            ],
        );
        let pack = read(folder.to_str().unwrap()).unwrap();
        let other = read(&format!("{}#1", folder.display()));
        std::fs::remove_dir_all(&folder).ok();
        assert!(other.is_none() && pack.paths.len() == 2);
        assert_eq!(
            (
                shown(&pack, "m.d.ts"),
                shown(&pack, "m.ts"),
                shown(&pack, "m.x")
            ),
            ("b".into(), "a".into(), "a".into())
        );
    }

    #[test]
    fn reads_zed_and_loose_pictures() {
        let theme = r#"{"themes":[{"name":"Z","file_icons":{"rust":{"path":"./icons/rs.svg"},"image":{"path":"./icons/pic.svg"},"default":{"path":"./icons/any.svg"}},"directory_icons":{"collapsed":"./icons/dir.svg","expanded":"./icons/up.svg"}}]}"#;
        let zed = folder(
            "zed",
            &[
                ("icon_themes/z.json", theme),
                ("icons/rs.svg", ""),
                ("icons/pic.svg", ""),
                ("icons/any.svg", ""),
                ("icons/dir.svg", ""),
                ("icons/up.svg", ""),
            ],
        );
        let pack = read(zed.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&zed).ok();
        assert_eq!(
            ["a.rs", "b.png", "c.zzz"].map(|name| shown(&pack, name)),
            ["rs", "pic", "any"]
        );
        assert_ne!(pack.folder("x", true), pack.folder("x", false));
        let loose = folder(
            "loose",
            &[
                ("rust.svg", ""),
                ("php.png", ""),
                ("file.svg", ""),
                ("folder.svg", ""),
                ("folder-src.svg", ""),
            ],
        );
        let pack = read(loose.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&loose).ok();
        assert_eq!(
            ["a.rs", "b.php", "c.zzz"].map(|name| shown(&pack, name)),
            ["rust", "php", "file"]
        );
        assert_ne!(pack.folder("src", false), pack.folder("x", false));
    }
}
