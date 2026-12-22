use std::sync::{Arc, OnceLock};

use gpui::{App, Hsla, RenderImage};
use resvg::{tiny_skia, usvg};
use serde_json::json;
use theme::ThemeColors;

#[derive(Clone)]
pub struct Figure {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

const MATH_PAD: f64 = 1.;
const MOST: f32 = 8192.;

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            for font in assets::Assets::fonts() {
                fonts.load_font_data(font.to_vec());
            }
            Arc::new(fonts)
        })
        .clone()
}

pub fn tree(svg: &[u8]) -> Result<usvg::Tree, String> {
    let options = usvg::Options {
        fontdb: fonts(),
        font_family: "Geist".into(),
        ..Default::default()
    };
    usvg::Tree::from_data(svg, &options).map_err(|error| error.to_string())
}

pub fn discard(image: Arc<RenderImage>, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(1))
            .await;
        cx.update(|cx| cx.drop_image(image, None)).ok();
    })
    .detach();
}

pub fn pixels(tree: &usvg::Tree, scale: f32) -> Option<image::RgbaImage> {
    let size = tree.size();
    let scale = scale.min(MOST / size.width()).min(MOST / size.height());
    part(tree, scale, [0., 0., size.width(), size.height()])
}

pub fn part(
    tree: &usvg::Tree,
    scale: f32,
    [x, y, width, height]: [f32; 4],
) -> Option<image::RgbaImage> {
    let (width, height) = (
        (width * scale).ceil().max(1.),
        (height * scale).ceil().max(1.),
    );
    let mut pixmap = tiny_skia::Pixmap::new(width as u32, height as u32)?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_row(scale, 0., 0., scale, -x * scale, -y * scale),
        &mut pixmap.as_mut(),
    );
    let mut out = image::RgbaImage::new(width as u32, height as u32);
    for (from, to) in pixmap.pixels().iter().zip(out.pixels_mut()) {
        let color = from.demultiply();
        *to = image::Rgba([color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Some(out)
}

pub fn texture(mut pixels: image::RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

pub fn draw(svg: &str, depth: f32, scale: f32) -> Result<Figure, String> {
    let tree = tree(svg.as_bytes())?;
    let image = pixels(&tree, scale).ok_or("it is too large")?;
    Ok(Figure {
        image: texture(image),
        width: tree.size().width(),
        height: tree.size().height(),
        depth,
    })
}

pub fn draw_within(svg: &str, most: f32, scale: f32) -> Result<Figure, String> {
    let tree = tree(svg.as_bytes())?;
    let fit = (most / tree.size().width()).min(1.);
    let image = pixels(&tree, scale * fit).ok_or("it is too large")?;
    Ok(Figure {
        image: texture(image),
        width: tree.size().width() * fit,
        height: tree.size().height() * fit,
        depth: 0.,
    })
}

pub fn math(source: &str, display: bool, size: f32, color: Hsla) -> Result<(String, f32), String> {
    let nodes = ratex_parser::parse(source).map_err(|error| error.message)?;
    let color = color.to_rgb();
    let options = ratex_layout::LayoutOptions {
        style: if display {
            ratex_types::math_style::MathStyle::Display
        } else {
            ratex_types::math_style::MathStyle::Text
        },
        color: ratex_types::color::Color::rgb(color.r, color.g, color.b),
        ..Default::default()
    };
    let laid = ratex_layout::layout(&nodes, &options);
    let svg = ratex_svg::render_to_svg(
        &ratex_layout::to_display_list(&laid),
        &ratex_svg::SvgOptions {
            font_size: size as f64,
            padding: MATH_PAD,
            stroke_width: 1.,
            embed_glyphs: true,
            ..Default::default()
        },
    );
    Ok((svg, (laid.depth * size as f64 + MATH_PAD) as f32))
}

pub fn paper() -> ThemeColors {
    let tone = |value: u32| gpui::Hsla::from(gpui::rgb(value));
    ThemeColors {
        text: tone(0x1f2328),
        text_muted: tone(0x59636e),
        text_accent: tone(0x8250df),
        editor: tone(0xffffff),
        surface: tone(0xf6f8fa),
        element: tone(0xf0f2f6),
        border: tone(0xd0d7de),
        accent: tone(0x6f5ce0),
        info: tone(0x2f7bd9),
        success: tone(0x2da160),
        warning: tone(0xd49a1f),
        danger: tone(0xd1453b),
        ..theme::Theme::midnight().colors
    }
}

fn hex(color: Hsla, behind: Hsla) -> String {
    let color = behind.blend(color).to_rgb();
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    )
}

pub fn diagram(source: &str, colors: &ThemeColors) -> Result<String, String> {
    let paint = |color: Hsla| hex(color, colors.editor);
    let (text, node, border, line) = (
        paint(colors.text),
        paint(colors.element),
        paint(colors.accent),
        paint(colors.text_muted),
    );
    let note = paint(colors.warning.opacity(0.16));
    let family = "Geist, Noto Sans, sans-serif";
    let shades = [
        colors.accent,
        colors.info,
        colors.success,
        colors.warning,
        colors.danger,
        colors.text_accent,
    ];
    let mut look = json!({
        "darkMode": colors.editor.l < 0.5, "fontFamily": family, "background": paint(colors.editor), "useGradient": false, "dropShadow": "none",
        "primaryColor": node, "primaryBorderColor": border, "primaryTextColor": text, "lineColor": line, "textColor": text, "titleColor": text,
        "secondaryColor": paint(colors.surface), "tertiaryColor": paint(colors.surface), "clusterBkg": paint(colors.surface), "clusterBorder": paint(colors.border),
        "edgeLabelBackground": paint(colors.editor), "noteBkgColor": note, "noteTextColor": text, "noteBorderColor": paint(colors.warning),
        "actorLineColor": paint(colors.border), "pieStrokeColor": paint(colors.editor), "pieOuterStrokeColor": paint(colors.border), "pieTitleTextColor": text, "pieSectionTextColor": text, "pieLegendTextColor": text,
        "rowOdd": paint(colors.surface), "rowEven": node, "attributeBackgroundColorOdd": paint(colors.surface), "attributeBackgroundColorEven": node,
    });
    for ix in 0..12 {
        look[format!("pie{}", ix + 1)] = json!(paint(shades[ix % 6].opacity(0.55)));
        look[format!("cScale{ix}")] = json!(paint(shades[ix % 6].opacity(0.35)));
        look[format!("cScaleLabel{ix}")] = json!(text);
        if ix < 8 {
            look[format!("git{ix}")] = json!(paint(shades[ix % 6]));
            look[format!("gitBranchLabel{ix}")] = json!(paint(colors.editor));
        }
    }
    let options = json!({ "theme": "base", "htmlLabels": false, "fontFamily": family, "flowchart": { "htmlLabels": false, "curve": "basis" }, "themeVariables": look });
    let engine = merman::MermaidEngine::new()
        .with_site_config(merman::SourcePresentationConfig::from_value(options));
    let drawn = merman::Renderer::new()
        .with_presentation_engine(engine)
        .render_svg(source)
        .map_err(|error| error.to_string())?;
    Ok(drawn.svg().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_math() {
        for source in [
            r"\frac{-b \pm \sqrt{b^2-4ac}}{2a}",
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
            r"\sum_{i=0}^n i^2",
            r"\ce{H2O}",
        ] {
            let (svg, depth) = math(source, true, 16., gpui::white()).unwrap();
            let figure = draw(&svg, depth, 2.).unwrap();
            assert!(
                figure.width > 8. && figure.height > depth && !svg.contains("<text"),
                "{source}"
            );
        }
        assert!(math(r"\nothing{x", true, 16., gpui::white()).is_err());
    }

    #[test]
    fn draws_diagrams() {
        let colors = theme::Theme::midnight().colors;
        for source in [
            "flowchart TD\n A[One] --> B{Two}\n B -- yes --> C((Three))",
            "sequenceDiagram\n A->>B: Hi\n B-->>A: Bye",
            "classDiagram\n Animal <|-- Duck",
            "stateDiagram-v2\n [*] --> Idle",
            "erDiagram\n USER ||--o{ ORDER : places",
            "pie\n \"A\" : 3\n \"B\" : 1",
            "gantt\n dateFormat YYYY-MM-DD\n section A\n One :a1, 2026-01-01, 3d",
            "mindmap\n root\n  one\n  two",
            "gitGraph\n commit\n branch dev\n commit",
        ] {
            let svg = diagram(source, &colors).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert!(draw(&svg, 0., 1.).unwrap().width > 20., "{source}");
        }
        assert!(diagram("flowchart TD\n A[[[", &colors).is_err());
        assert!(diagram("hello", &colors).is_err());
    }
}
