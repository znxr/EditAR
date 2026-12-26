use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::SystemTime,
};

use gpui::{
    Bounds, ClipboardItem, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, RenderImage, ScrollDelta, ScrollWheelEvent, Task,
    canvas, img, point, size,
};
use serde_json::json;
use ui::{ContextMenu, EmptyState, prelude::*};

use crate::{settings, viewer::figures};

pub const KINDS: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "avif", "tiff", "tif",
];
const SMALL: f32 = 4_000_000.;
const MOST_PIXELS: f32 = 16_000_000.;
const THUMB: f32 = 1_500_000.;
pub const THUMB_HEIGHT: f32 = 360.;
const LONGEST: f32 = 8192.;
const PAD: Pixels = px(24.);
const CHECK: u32 = 10;

#[derive(Clone)]
enum Content {
    Pixels(Arc<image::RgbaImage>),
    Moving(Arc<RenderImage>),
    Vector(Arc<resvg::usvg::Tree>),
}

struct Picture {
    content: Content,
    width: f32,
    height: f32,
    kind: String,
    bytes: u64,
}

type Area = [u32; 4];

struct Detail {
    level: i32,
    area: Area,
    image: Arc<RenderImage>,
}

#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Whole,
    Free,
}

pub struct ImageView {
    pub path: PathBuf,
    changed: Option<SystemTime>,
    picture: Option<Result<Picture, String>>,
    base: Option<(i32, Arc<RenderImage>)>,
    detail: Option<Detail>,
    wanted: Option<Task<()>>,
    loading: Option<Task<()>>,
    zoom: f32,
    center: gpui::Point<f32>,
    fit: Fit,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<(gpui::Point<Pixels>, gpui::Point<f32>)>,
    pointer: Option<gpui::Point<Pixels>>,
    checks: [Option<Arc<RenderImage>>; 2],
    pub focus: FocusHandle,
}

impl Focusable for ImageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn read(path: &Path) -> Result<Picture, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let count = bytes.len() as u64;
    if path
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case("svg"))
    {
        let tree = figures::tree(&bytes)?;
        let size = tree.size();
        return Ok(Picture {
            width: size.width(),
            height: size.height(),
            content: Content::Vector(Arc::new(tree)),
            kind: "SVG".into(),
            bytes: count,
        });
    }
    let format = image::guess_format(&bytes)
        .or(image::ImageFormat::from_path(path))
        .map_err(|error| error.to_string())?;
    let kind = format!("{format:?}").to_uppercase();
    let frames = match format {
        image::ImageFormat::Gif => {
            use image::AnimationDecoder;
            let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&bytes))
                .map_err(|error| error.to_string())?;
            decoder
                .into_frames()
                .take(600)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        }
        image::ImageFormat::WebP => {
            use image::AnimationDecoder;
            let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
                .map_err(|error| error.to_string())?;
            if decoder.has_animation() {
                decoder
                    .into_frames()
                    .take(600)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    if frames.len() > 1 {
        let (width, height) = frames[0].buffer().dimensions();
        let frames: Vec<_> = frames
            .into_iter()
            .map(|mut frame| {
                frame
                    .buffer_mut()
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(|pixel| pixel.swap(0, 2));
                frame
            })
            .collect();
        return Ok(Picture {
            width: width as f32,
            height: height as f32,
            content: Content::Moving(Arc::new(RenderImage::new(frames))),
            kind,
            bytes: count,
        });
    }
    let image = image::load_from_memory_with_format(&bytes, format)
        .map_err(|error| error.to_string())?
        .into_rgba8();
    Ok(Picture {
        width: image.width() as f32,
        height: image.height() as f32,
        content: Content::Pixels(Arc::new(image)),
        kind,
        bytes: count,
    })
}

fn density(level: i32) -> f32 {
    if level > 0 {
        level as f32
    } else {
        1. / (1u32 << -level) as f32
    }
}

fn level(zoom: f32) -> i32 {
    if zoom > 1. {
        zoom.ceil() as i32
    } else {
        Some(-((1. / zoom).log2().floor() as i32))
            .filter(|down| *down < 0)
            .unwrap_or(1)
    }
}

fn lower(level: i32) -> i32 {
    match level {
        1 => -1,
        _ => level - 1,
    }
}

fn fits(width: f32, height: f32, level: i32, most: f32) -> bool {
    let scale = density(level);
    width * height * scale * scale <= most && width.max(height) * scale <= LONGEST
}

fn base_level(width: f32, height: f32) -> i32 {
    let mut level = 1;
    while !fits(width, height, level, SMALL) {
        level = lower(level);
    }
    level
}

fn wanted(zoom: f32, (width, height): (f32, f32), seen: [f32; 4]) -> (i32, Area) {
    let whole = [0, 0, width.ceil() as u32, height.ceil() as u32];
    let mut level = level(zoom);
    if fits(width, height, level, SMALL) {
        return (level, whole);
    }
    let step = if level < 0 { 1u32 << -level } else { 1 };
    let grow = |from: f32, to: f32, most: u32| {
        let extra = (to - from) * 0.2;
        let start = (from - extra).max(0.) as u32 / step * step;
        (
            start,
            (((to + extra).ceil() as u32).div_ceil(step) * step)
                .min(most)
                .max(start + 1)
                - start,
        )
    };
    let ((x, wide), (y, tall)) = (
        grow(seen[0], seen[2], whole[2]),
        grow(seen[1], seen[3], whole[3]),
    );
    while !fits(wide as f32, tall as f32, level, MOST_PIXELS) {
        level = lower(level);
    }
    (level, [x, y, wide, tall])
}

fn covers(area: Area, seen: [f32; 4]) -> bool {
    area[0] as f32 <= seen[0]
        && area[1] as f32 <= seen[1]
        && (area[0] + area[2]) as f32 >= seen[2]
        && (area[1] + area[3]) as f32 >= seen[3]
}

fn build(content: &Content, level: i32, [x, y, width, height]: Area) -> Option<Arc<RenderImage>> {
    use image::imageops;
    Some(match content {
        Content::Moving(image) => image.clone(),
        Content::Vector(tree) => figures::texture(figures::part(
            tree,
            density(level),
            [x, y, width, height].map(|one| one as f32),
        )?),
        Content::Pixels(image) => {
            let part = imageops::crop_imm(image.as_ref(), x, y, width, height);
            figures::texture(match level {
                1 => part.to_image(),
                2.. => imageops::resize(
                    &*part,
                    width * level as u32,
                    height * level as u32,
                    imageops::FilterType::Nearest,
                ),
                _ => {
                    imageops::thumbnail(&*part, (width >> -level).max(1), (height >> -level).max(1))
                }
            })
        }
    })
}

struct Thumb;

impl gpui::Asset for Thumb {
    type Source = (PathBuf, Option<SystemTime>);
    type Output = Result<Arc<RenderImage>, gpui::ImageCacheError>;

    fn load(
        (path, _): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_spawn(async move {
            let picture =
                read(&path).map_err(|error| gpui::ImageCacheError::Asset(error.into()))?;
            let mut level = 1;
            while !fits(picture.width, picture.height, level, THUMB) {
                level = lower(level);
            }
            build(
                &picture.content,
                level,
                [
                    0,
                    0,
                    picture.width.ceil() as u32,
                    picture.height.ceil() as u32,
                ],
            )
            .ok_or(gpui::ImageCacheError::Asset("It is too large".into()))
        })
    }
}

fn proportions(path: &Path) -> Option<(f32, f32)> {
    thread_local!(static KNOWN: RefCell<HashMap<(PathBuf, SystemTime), Option<(f32, f32)>>> = RefCell::default());
    let key = (
        path.to_path_buf(),
        std::fs::metadata(path)
            .and_then(|data| data.modified())
            .ok()?,
    );
    KNOWN.with_borrow_mut(|known| {
        *known.entry(key).or_insert_with(|| {
            image::image_dimensions(path)
                .ok()
                .map(|(width, height)| (width as f32, height as f32))
        })
    })
}

fn show(path: PathBuf, window: &mut Window, cx: &mut App) {
    crate::workspace::act(window, cx, move |workspace, window, cx| {
        workspace.show_file(path, window, cx)
    });
}

fn picture_menu(menu: ContextMenu, path: &Path) -> ContextMenu {
    let [open, outside, folder, image, copied] = std::array::from_fn(|_| path.to_path_buf());
    let menu = menu.entry("Open", Some(IconName::Eye), move |window, cx| {
        show(open.clone(), window, cx)
    });
    let menu = if crate::agent::is_picture(path) {
        menu.entry(
            "Open with the default app",
            Some(IconName::ExternalLink),
            move |_, cx| cx.open_url(&crate::language::lsp::uri(&outside)),
        )
    } else {
        menu
    };
    menu.entry(
        "Show in the file manager",
        Some(IconName::FolderOpen),
        move |_, _| crate::os::reveal(&folder),
    )
    .separator()
    .entry("Copy image", Some(IconName::Copy), move |_, cx| {
        let path = image.clone();
        let work = cx.background_spawn(async move { png(&read(&path).ok()?.content) });
        cx.spawn(async move |cx| {
            if let Some(bytes) = work.await {
                cx.update(|cx| copy_png(bytes, cx)).ok();
            }
        })
        .detach();
    })
    .entry("Copy path", Some(IconName::Copy), move |_, cx| {
        crate::actions::copy(copied.to_string_lossy().into_owned(), cx)
    })
}

fn png(content: &Content) -> Option<Vec<u8>> {
    let image = match content {
        Content::Pixels(image) => image.as_ref().clone(),
        Content::Vector(tree) => figures::pixels(tree, 2.)?,
        Content::Moving(_) => return None,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .ok()
        .map(|_| bytes.into_inner())
}

fn copy_png(bytes: Vec<u8>, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        bytes,
    )));
}

pub fn thumbnail(id: impl Into<ElementId>, path: PathBuf, cx: &App) -> AnyElement {
    let size = proportions(&path);
    let colors = cx.theme().colors;
    let (shown, held) = (path.clone(), path.clone());
    let source = move |window: &mut Window, cx: &mut App| {
        let changed = std::fs::metadata(&shown)
            .and_then(|data| data.modified())
            .ok();
        window.use_asset::<Thumb>(&(shown.clone(), changed), cx)
    };
    let note = |text: &'static str| {
        move || {
            div()
                .p_3()
                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                .into_any_element()
        }
    };
    h_flex()
        .w_full()
        .child(
            div()
                .id(id)
                .max_w_full()
                .rounded_md()
                .overflow_hidden()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.code_block)
                .cursor_pointer()
                .hover(|style| style.border_color(colors.accent))
                .context_menu(move |menu, _, _| picture_menu(menu, &held))
                .on_click(move |_, window, cx| show(path.clone(), window, cx))
                .map(|this| match size {
                    Some((width, height)) => {
                        let mut shown = this
                            .w_full()
                            .max_w(px(width.min(THUMB_HEIGHT * width / height) + 2.));
                        shown.style().aspect_ratio = Some(width / height);
                        shown
                    }
                    None => this,
                })
                .child(
                    img(source)
                        .when(size.is_some(), |this| this.size_full())
                        .max_w_full()
                        .max_h(px(THUMB_HEIGHT))
                        .object_fit(ObjectFit::ScaleDown)
                        .with_loading(note("Loading the image…"))
                        .with_fallback(note("This image can't be shown")),
                ),
        )
        .into_any_element()
}

fn checks(dark: bool) -> Arc<RenderImage> {
    let (a, b) = if dark { (34, 46) } else { (255, 226) };
    figures::texture(image::RgbaImage::from_fn(1200, 1200, |x, y| {
        let shade = if (x / CHECK + y / CHECK).is_multiple_of(2) {
            a
        } else {
            b
        };
        image::Rgba([shade, shade, shade, 255])
    }))
}

impl ImageView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            path,
            changed: None,
            picture: None,
            base: None,
            detail: None,
            wanted: None,
            loading: None,
            zoom: 1.,
            center: point(0., 0.),
            fit: Fit::Whole,
            bounds: Rc::default(),
            drag: None,
            pointer: None,
            checks: [None, None],
            focus: cx.focus_handle().tab_stop(true),
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.changed = std::fs::metadata(&path)
            .and_then(|data| data.modified())
            .ok();
        let work = cx.background_spawn(async move {
            let picture = read(&path)?;
            let level = if matches!(picture.content, Content::Moving(_)) {
                1
            } else {
                base_level(picture.width, picture.height)
            };
            let base = build(
                &picture.content,
                level,
                [
                    0,
                    0,
                    picture.width.ceil() as u32,
                    picture.height.ceil() as u32,
                ],
            )
            .ok_or("It is too large")?;
            Ok((picture, level, base))
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (picture, base) = match work.await {
                Ok((picture, level, base)) => (Ok(picture), Some((level, base))),
                Err(error) => (Err(error), None),
            };
            this.update(cx, |this, cx| {
                let size = |picture: &Option<Result<Picture, String>>| {
                    picture
                        .as_ref()
                        .and_then(|picture| picture.as_ref().ok())
                        .map(|picture| (picture.width, picture.height))
                };
                let picture = Some(picture);
                if size(&this.picture) != size(&picture) {
                    (this.fit, this.center) = (
                        Fit::Whole,
                        size(&picture).map_or(point(0., 0.), |(width, height)| {
                            point(width / 2., height / 2.)
                        }),
                    );
                }
                this.picture = picture;
                this.wanted = None;
                this.release(cx);
                this.base = base;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn release(&mut self, cx: &mut App) {
        for old in self
            .base
            .take()
            .map(|(_, image)| image)
            .into_iter()
            .chain(self.detail.take().map(|detail| detail.image))
            .chain(self.checks.iter_mut().filter_map(Option::take))
        {
            figures::discard(old, cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if std::fs::metadata(&self.path)
            .and_then(|data| data.modified())
            .ok()
            != self.changed
        {
            self.load(cx);
        }
    }

    fn size(&self) -> Option<(f32, f32)> {
        let picture = self.picture.as_ref()?.as_ref().ok()?;
        Some((picture.width, picture.height))
    }

    fn whole(&self, scale: f32) -> f32 {
        let (Some((width, height)), view) = (self.size(), self.bounds.get().size) else {
            return 1.;
        };
        let room = (f32::from(view.width - PAD * 2.).max(40.) * scale / width)
            .min(f32::from(view.height - PAD * 2.).max(40.) * scale / height);
        if room >= 2. {
            room.floor()
                .min(if width.max(height) <= 256. { 16. } else { 2. })
                .min(
                    ((view.width.min(view.height) * 0.6) / px(1.) * scale / width.max(height))
                        .floor()
                        .max(1.),
                )
        } else {
            room.min(1.)
        }
    }

    fn scaled(
        &mut self,
        zoom: f32,
        at: Option<gpui::Point<Pixels>>,
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        let old = self.zoom;
        self.zoom = zoom.clamp(0.02, 64.);
        self.fit = Fit::Free;
        if let Some(at) = at {
            let away = at - self.bounds.get().center();
            let (x, y) = (f32::from(away.x) * scale, f32::from(away.y) * scale);
            self.center = point(
                self.center.x + x / old - x / self.zoom,
                self.center.y + y / old - y / self.zoom,
            );
        }
        self.keep(scale);
        cx.notify();
    }

    fn keep(&mut self, scale: f32) {
        let Some((width, height)) = self.size() else {
            return;
        };
        let view = self.bounds.get().size;
        let hold = |center: f32, length: f32, room: f32| {
            let half = room * scale / self.zoom / 2.;
            if length <= half * 2. {
                length / 2.
            } else {
                center.clamp(
                    half.min(length / 2.) - 40. / self.zoom,
                    length - half.min(length / 2.) + 40. / self.zoom,
                )
            }
        };
        self.center = point(
            hold(self.center.x, width, view.width.into()),
            hold(self.center.y, height, view.height.into()),
        );
    }

    fn step(
        &mut self,
        closer: bool,
        at: Option<gpui::Point<Pixels>>,
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        const STOPS: [f32; 17] = [
            0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1., 1.5, 2., 3., 4., 6., 8., 12., 16., 32.,
        ];
        let next = if closer {
            STOPS.iter().find(|stop| **stop > self.zoom * 1.01)
        } else {
            STOPS.iter().rev().find(|stop| **stop < self.zoom * 0.99)
        };
        self.scaled(*next.unwrap_or(&self.zoom), at, scale, cx);
    }

    fn pan(&mut self, x: f32, y: f32, scale: f32, cx: &mut Context<Self>) {
        self.fit = Fit::Free;
        self.center = point(
            self.center.x - x * scale / self.zoom,
            self.center.y - y * scale / self.zoom,
        );
        self.keep(scale);
        cx.notify();
    }

    fn neighbours(&self) -> (Vec<PathBuf>, usize) {
        let mut all: Vec<PathBuf> = std::fs::read_dir(self.path.parent().unwrap_or(Path::new(".")))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().is_some_and(|end| {
                    KINDS
                        .iter()
                        .chain(&["svg"])
                        .any(|kind| end.eq_ignore_ascii_case(kind))
                })
            })
            .collect();
        let natural = |path: &PathBuf| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            name.as_bytes()
                .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
                .map(|part| {
                    let text = String::from_utf8_lossy(part).into_owned();
                    (text.parse::<u64>().unwrap_or(u64::MAX), text)
                })
                .collect::<Vec<_>>()
        };
        all.sort_by_cached_key(natural);
        let at = all.iter().position(|path| *path == self.path).unwrap_or(0);
        (all, at)
    }

    fn turn(&mut self, by: isize, cx: &mut Context<Self>) {
        let (all, at) = self.neighbours();
        if all.len() > 1 {
            self.path = all[(at as isize + by).rem_euclid(all.len() as isize) as usize].clone();
            self.picture = None;
            self.load(cx);
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let scale = window.scale_factor();
        let held = event.keystroke.modifiers;
        if held.control || held.platform || held.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "+" | "=" => self.step(true, None, scale, cx),
            "-" | "_" => self.step(false, None, scale, cx),
            "0" | "f" => {
                self.fit = Fit::Whole;
                cx.notify();
            }
            "1" => self.scaled(1., None, scale, cx),
            "2" => self.scaled(2., None, scale, cx),
            "4" => self.scaled(4., None, scale, cx),
            "8" => self.scaled(8., None, scale, cx),
            "left" if held.shift => self.pan(80., 0., scale, cx),
            "right" if held.shift => self.pan(-80., 0., scale, cx),
            "left" | "pageup" => self.turn(-1, cx),
            "right" | "pagedown" | "space" => self.turn(1, cx),
            "up" => self.pan(0., 80., scale, cx),
            "down" => self.pan(0., -80., scale, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn place(&self, scale: f32) -> Option<Bounds<Pixels>> {
        let (width, height) = self.size()?;
        let view = self.bounds.get();
        let unit = self.zoom / scale;
        let origin = view.center() - point(px(self.center.x * unit), px(self.center.y * unit));
        let snap = |value: Pixels| px((f32::from(value) * scale).round() / scale);
        Some(Bounds::new(
            point(snap(origin.x), snap(origin.y)),
            size(px(width * unit), px(height * unit)),
        ))
    }

    fn under(&self, scale: f32) -> Option<(u32, u32, Option<[u8; 4]>)> {
        let at = self.pointer.filter(|at| self.bounds.get().contains(at))?;
        let area = self.place(scale).filter(|area| area.contains(&at))?;
        let away = at - area.origin;
        let (x, y) = (
            (f32::from(away.x) * scale / self.zoom) as u32,
            (f32::from(away.y) * scale / self.zoom) as u32,
        );
        let color = match &self.picture.as_ref()?.as_ref().ok()?.content {
            Content::Pixels(image) if x < image.width() && y < image.height() => {
                Some(image.get_pixel(x, y).0)
            }
            _ => None,
        };
        Some((x, y, color))
    }

    fn prepare(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.fit == Fit::Whole
            && let Some((width, height)) = self.size()
        {
            self.zoom = self.whole(scale);
            self.center = point(width / 2., height / 2.);
        }
        let Some(Ok(picture)) = &self.picture else {
            return;
        };
        let (Some((base, _)), Some(seen), None) = (&self.base, self.seen(scale), &self.wanted)
        else {
            return;
        };
        if matches!(picture.content, Content::Moving(_)) || seen[2] <= seen[0] || seen[3] <= seen[1]
        {
            return;
        }
        let (width, height) = (picture.width, picture.height);
        let (level, area) = wanted(self.zoom, (width, height), seen);
        let edge = [(seen[2] - seen[0]) * 0.05, (seen[3] - seen[1]) * 0.05];
        let near = [
            (seen[0] - edge[0]).max(0.),
            (seen[1] - edge[1]).max(0.),
            (seen[2] + edge[0]).min(width),
            (seen[3] + edge[1]).min(height),
        ];
        let whole = area == [0, 0, width.ceil() as u32, height.ceil() as u32];
        if whole && level == *base
            || self
                .detail
                .as_ref()
                .is_some_and(|detail| detail.level == level && covers(detail.area, near))
        {
            return;
        }
        let content = picture.content.clone();
        let work = cx.background_spawn(async move { build(&content, level, area) });
        self.wanted = Some(cx.spawn(async move |this, cx| {
            let made = work.await;
            this.update(cx, |this, cx| {
                this.wanted = None;
                if let Some(image) = made
                    && let Some(old) = this.detail.replace(Detail { level, area, image })
                {
                    figures::discard(old.image, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn shown(&self, scale: f32) -> Option<(Arc<RenderImage>, [f32; 4])> {
        let (width, height) = self.size()?;
        let seen = self.seen(scale)?;
        let whole = matches!(&self.base, Some((base, _)) if *base == level(self.zoom));
        match self
            .detail
            .as_ref()
            .filter(|detail| !whole && covers(detail.area, seen))
        {
            Some(detail) => Some((detail.image.clone(), detail.area.map(|one| one as f32))),
            None => Some((self.base.as_ref()?.1.clone(), [0., 0., width, height])),
        }
    }

    fn seen(&self, scale: f32) -> Option<[f32; 4]> {
        let (width, height) = self.size()?;
        let view = self.bounds.get().size;
        let (half_x, half_y) = (
            f32::from(view.width) * scale / self.zoom / 2.,
            f32::from(view.height) * scale / self.zoom / 2.,
        );
        Some([
            (self.center.x - half_x).max(0.),
            (self.center.y - half_y).max(0.),
            (self.center.x + half_x).min(width),
            (self.center.y + half_y).min(height),
        ])
    }

    fn bar(&mut self, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let small =
            |text: String, color: Color| Label::new(text).size(LabelSize::XSmall).color(color);
        let (all, at) = self.neighbours();
        let about = self
            .picture
            .as_ref()
            .and_then(|picture| picture.as_ref().ok())
            .map(|picture| {
                let weight = match picture.bytes {
                    0..1_000 => format!("{} B", picture.bytes),
                    1_000..1_000_000 => format!("{:.1} KB", picture.bytes as f64 / 1e3),
                    _ => format!("{:.1} MB", picture.bytes as f64 / 1e6),
                };
                format!(
                    "{:.0} × {:.0}   {}   {weight}",
                    picture.width, picture.height, picture.kind
                )
            });
        let spot = self.under(scale);
        let ground = settings::text("image_background", cx);
        let next = match ground.as_str() {
            "Squares" => "Dark",
            "Dark" => "Light",
            _ => "Squares",
        };
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            IconButton::new(id, icon)
                .size(ButtonSize::Compact)
                .tooltip(tip)
        };
        h_flex()
            .flex_none()
            .w_full()
            .h(ui::fit(34., 28.))
            .px_2()
            .gap_1()
            .bg(colors.surface)
            .border_t_1()
            .border_color(colors.border_variant)
            .when(all.len() > 1, |this| {
                this.child(
                    button(
                        "image-previous",
                        IconName::ChevronLeft,
                        "Previous image (←)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.turn(-1, cx))),
                )
                .child(small(format!("{} / {}", at + 1, all.len()), Color::Muted))
                .child(
                    button("image-next", IconName::ChevronRight, "Next image (→)")
                        .on_click(cx.listener(|this, _, _, cx| this.turn(1, cx))),
                )
            })
            .children(about.map(|about| div().px_2().child(small(about, Color::Muted))))
            .children(spot.map(|(x, y, color)| {
                h_flex()
                    .gap_1p5()
                    .child(small(format!("{x}, {y}"), Color::Placeholder).mono())
                    .children(color.map(|[r, g, b, a]| {
                        let shown = gpui::rgba(
                            (r as u32) << 24 | (g as u32) << 16 | (b as u32) << 8 | a as u32,
                        );
                        let text = if a == 255 {
                            format!("#{r:02x}{g:02x}{b:02x}")
                        } else {
                            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
                        };
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .size(rems_from_px(11.))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(colors.border)
                                    .bg(shown),
                            )
                            .child(small(text, Color::Muted).mono())
                    }))
            }))
            .child(div().flex_1())
            .child(
                button("image-ground", IconName::Layers, "Change the background")
                    .on_click(move |_, _, cx| settings::set("image_background", json!(next), cx)),
            )
            .child(
                button("image-copy", IconName::Copy, "Copy the image")
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                button("image-out", IconName::Minus, "Zoom out (-)").on_click(cx.listener(
                    |this, _, window, cx| this.step(false, None, window.scale_factor(), cx),
                )),
            )
            .child(
                Button::new("image-zoom", format!("{:.0}%", self.zoom * 100.))
                    .size(ButtonSize::Compact)
                    .style(ButtonStyle::Ghost)
                    .tooltip("Real size (1)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.scaled(1., None, window.scale_factor(), cx)
                    })),
            )
            .child(button("image-in", IconName::Plus, "Zoom in (+)").on_click(
                cx.listener(|this, _, window, cx| this.step(true, None, window.scale_factor(), cx)),
            ))
            .child(
                button("image-fit", IconName::Maximize2, "Fit (0)")
                    .selected(self.fit == Fit::Whole)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fit = Fit::Whole;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(picture)) = &self.picture else {
            return;
        };
        if let Some(bytes) = png(&picture.content) {
            copy_png(bytes, cx);
        }
    }
}

impl Render for ImageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let scale = window.scale_factor();
        self.prepare(scale, cx);
        let view = self.bounds.get();
        let place = self
            .place(scale)
            .map(|area| Bounds::new(area.origin - view.origin, area.size));
        let ground = settings::text("image_background", cx);
        let dark = colors.editor.l < 0.5;
        let checks = (ground == "Squares").then(|| {
            self.checks[dark as usize]
                .get_or_insert_with(|| checks(dark))
                .clone()
        });
        let large = place.is_some_and(|place| {
            place.size.width > view.size.width || place.size.height > view.size.height
        });
        let (probe, old, weak) = (self.bounds.clone(), view, cx.entity().downgrade());
        let body = match (&self.picture, place) {
            (Some(Err(error)), _) => EmptyState::new(
                IconName::AlertCircle,
                "This image could not be read",
                error.clone(),
            )
            .into_any_element(),
            (Some(Ok(_)), Some(place)) => div()
                .absolute()
                .left(place.origin.x)
                .top(place.origin.y)
                .w(place.size.width)
                .h(place.size.height)
                .overflow_hidden()
                .map(|this| match ground.as_str() {
                    "Dark" => this.bg(gpui::rgb(0x16181d)),
                    "Light" => this.bg(gpui::rgb(0xffffff)),
                    _ => this,
                })
                .children(checks.map(|checks| {
                    let shown = Bounds::new(point(-place.origin.x, -place.origin.y), view.size)
                        .intersect(&Bounds::new(point(px(0.), px(0.)), place.size));
                    let side = px(600.);
                    let (first_x, first_y) = (
                        (shown.left() / side).floor().max(0.) as usize,
                        (shown.top() / side).floor().max(0.) as usize,
                    );
                    let (last_x, last_y) = (
                        (shown.right() / side).ceil() as usize,
                        (shown.bottom() / side).ceil() as usize,
                    );
                    div().absolute().size_full().children(
                        (first_y..last_y.min(first_y + 8))
                            .flat_map(|y| (first_x..last_x.min(first_x + 10)).map(move |x| (x, y)))
                            .map(|(x, y)| {
                                img(checks.clone())
                                    .absolute()
                                    .left(side * x as f32)
                                    .top(side * y as f32)
                                    .w(side)
                                    .h(side)
                            })
                            .collect::<Vec<_>>(),
                    )
                }))
                .children(self.shown(scale).map(|(image, [x, y, wide, tall])| {
                    let unit = self.zoom / scale;
                    img(image)
                        .id("image-pixels")
                        .absolute()
                        .left(px(x * unit))
                        .top(px(y * unit))
                        .w(px(wide * unit))
                        .h(px(tall * unit))
                        .object_fit(ObjectFit::Fill)
                }))
                .into_any_element(),
            _ => div().into_any_element(),
        };
        let stage = div()
            .id("image-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(colors.editor)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        probe.set(bounds);
                        if bounds != old {
                            cx.defer(move |cx| {
                                weak.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(body)
            .when(large, |this| {
                if self.drag.is_some() {
                    this.cursor_grabbing()
                } else {
                    this.cursor_grab()
                }
            })
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let scale = window.scale_factor();
                let delta = event.delta.pixel_delta(px(40.));
                let smooth = matches!(event.delta, ScrollDelta::Pixels(_));
                if event.modifiers.shift
                    || smooth && !event.modifiers.control && !event.modifiers.platform
                {
                    let (x, y) = if event.modifiers.shift && delta.x == px(0.) {
                        (delta.y, px(0.))
                    } else {
                        (delta.x, delta.y)
                    };
                    this.pan(x.into(), y.into(), scale, cx);
                } else {
                    this.scaled(
                        this.zoom * (f32::from(delta.y) / if smooth { 200. } else { 600. }).exp(),
                        Some(event.position),
                        scale,
                        cx,
                    );
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    if event.click_count == 2 {
                        match this.fit {
                            Fit::Whole if this.zoom != 1. => {
                                this.scaled(1., Some(event.position), window.scale_factor(), cx)
                            }
                            Fit::Whole => {
                                this.scaled(4., Some(event.position), window.scale_factor(), cx)
                            }
                            Fit::Free => this.fit = Fit::Whole,
                        }
                    } else {
                        this.drag = Some((event.position, this.center));
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag = Some((event.position, this.center))
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.pointer = Some(event.position);
                if event.pressed_button.is_none() {
                    this.drag = None;
                }
                if let Some((from, center)) = this.drag {
                    let scale = window.scale_factor();
                    let moved = event.position - from;
                    if this.fit == Fit::Free || moved.x.abs() + moved.y.abs() > px(3.) {
                        this.fit = Fit::Free;
                        this.center = point(
                            center.x - f32::from(moved.x) * scale / this.zoom,
                            center.y - f32::from(moved.y) * scale / this.zoom,
                        );
                        this.keep(scale);
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            );
        v_flex()
            .key_context("ImageView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .child(stage)
            .child(self.bar(scale, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_only_what_is_seen() {
        assert_eq!([0.2, 0.6, 1., 1.2, 64.].map(level), [-2, 1, 1, 2, 64]);
        assert_eq!((base_level(100., 100.), base_level(6000., 4000.)), (1, -2));
        assert_eq!(
            wanted(6., (160., 96.), [0., 0., 160., 96.]),
            (6, [0, 0, 160, 96])
        );
        for zoom in [0.02f32, 0.3, 0.9, 1., 1.01, 3.3, 17., 64.] {
            for (width, height) in [
                (800f32, 800f32),
                (6000., 4000.),
                (40., 1600.),
                (20000., 300.),
                (1., 1.),
            ] {
                for at in [0f32, 0.3, 0.98] {
                    let (wide, tall) = ((2560. / zoom).min(width), (1400. / zoom).min(height));
                    let (x, y) = ((width - wide) * at, (height - tall) * at);
                    let seen = [x, y, x + wide, y + tall];
                    let (level, area) = wanted(zoom, (width, height), seen);
                    assert!(
                        covers(area, seen)
                            && fits(area[2] as f32, area[3] as f32, level, MOST_PIXELS),
                        "{zoom} {width} {seen:?} {area:?}"
                    );
                    assert!(
                        area[0] + area[2] <= width as u32 && area[1] + area[3] <= height as u32
                    );
                }
            }
        }
    }

    #[test]
    fn keeps_pixels_sharp() {
        let image = image::RgbaImage::from_fn(4, 1, |x, _| {
            image::Rgba([if x == 1 { 255 } else { 0 }, 0, 0, 255])
        });
        let made = build(&Content::Pixels(Arc::new(image)), 4, [1, 0, 2, 1]).unwrap();
        let bytes = made.as_bytes(0).unwrap();
        assert_eq!(
            (bytes.len(), bytes[3 * 4 + 2], bytes[4 * 4 + 2]),
            (8 * 4 * 4, 255, 0)
        );
    }
}
