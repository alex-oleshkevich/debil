//! Mermaid diagrams in answers and files, drawn as pictures.

use crate::picture::{self, Drawn, Source};
use crate::theme::{self, palette};
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::text::{MarkdownNode, TextView, markdown_ast::Node};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use merman::theme::{Appearance, ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "mermaid";
const LARGEST_SOURCE: usize = 40_000;
/// Pixels on one side. Anything larger is drawn smaller.
const LARGEST_SIDE: f32 = 6000.;
const KEPT: usize = 60;
/// One that was drawn on the screen this recently may still be there.
const RECENT: Duration = Duration::from_secs(5);

#[derive(Clone)]
enum Drawing {
    Busy,
    Done(Drawn),
    Failed(String),
}

/// Text, whether it is dark, and the scale of the screen in percent.
type Key = (SharedString, bool, u32);

#[derive(Default)]
struct Drawings(HashMap<Key, (Drawing, Instant)>);

impl Global for Drawings {}

/// Code blocks with a diagram show it. While it is still being written they show the code.
pub fn with_diagrams(view: TextView) -> TextView {
    view.markdown_block_parser(|node, cx| {
        let Node::Code(code) = node else { return None };
        let source = cx.node_source(node)?.trim_end();
        let closed = source.lines().count() > 2 && source.ends_with(['`', '~']);
        (closed && code.lang.as_deref() == Some(NAME)).then(|| {
            MarkdownNode::new(NAME, ())
                .text(code.value.clone())
                .markdown(source.to_owned())
                .accessibility_label("Diagram")
        })
    })
    .markdown_block_renderer(NAME, |node, window, cx| {
        let place = node.source_range().map_or(0, |range| range.start);
        diagram(place, node.as_text().to_owned().into(), window, cx)
    })
}

pub fn diagram(
    id: impl Into<ElementId>,
    source: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = palette(cx);
    let id = id.into();
    let body = match drawing(source.clone(), window, cx) {
        Drawing::Busy => h_flex()
            .h(px(120.))
            .justify_center()
            .child(busy(px(16.), p.soft))
            .into_any_element(),
        Drawing::Failed(why) => v_flex()
            .gap_2()
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size)
                    .child(visible(&source)),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.soft)
                    .child(format!("This diagram cannot be drawn: {}", visible(&why))),
            )
            .into_any_element(),
        Drawing::Done(picture) => {
            let source = Source::Drawn(picture.clone());
            let large = source.clone();
            div()
                .id("picture")
                .role(Role::Button)
                .tab_index(0)
                .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                .aria_label("Diagram, show it large")
                .cursor_pointer()
                .flex()
                .justify_center()
                .child(
                    img(ImageSource::Render(picture.image))
                        .w(px(picture.width))
                        .max_w_full()
                        .aspect_ratio(picture.width / picture.height),
                )
                .on_click(move |_, window, cx| picture::enlarge(large.clone(), window, cx))
                .context_menu(move |menu, _, _| picture::menu(menu, source.clone()))
                .into_any_element()
        }
    };
    let copy = quiet("copy-diagram", cx)
        .xsmall()
        .icon(IconName::Copy)
        .tooltip("Copy the text of the diagram")
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()))
        });
    div()
        .id(id)
        .group("diagram")
        .relative()
        .w_full()
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(p.line)
        .bg(p.card)
        .child(body)
        .child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .invisible()
                .group_hover("diagram", |style| style.visible())
                .child(copy),
        )
        .into_any_element()
}

/// Draws in the background and looks again when it is done.
fn drawing(source: SharedString, window: &Window, cx: &mut App) -> Drawing {
    let dark = cx.theme().is_dark();
    // Enough for the large view as well.
    let scale = window.scale_factor() * 1.5;
    let key = (source, dark, (scale * 100.) as u32);
    let known = &mut cx.default_global::<Drawings>().0;
    if let Some((drawing, used)) = known.get_mut(&key) {
        *used = Instant::now();
        return drawing.clone();
    }
    let mut old = Vec::new();
    if known.len() >= KEPT {
        known.retain(|_, (drawing, used)| {
            let stays = matches!(drawing, Drawing::Busy) || used.elapsed() < RECENT;
            if let (false, Drawing::Done(picture)) = (stays, drawing) {
                old.push(picture.image.clone());
            }
            stays
        });
    }
    known.insert(key.clone(), (Drawing::Busy, Instant::now()));
    for image in old {
        cx.drop_image(image, None);
    }
    let text = key.0.clone();
    let colors = colors(cx);
    let work = cx.background_spawn(async move {
        // A diagram comes from a model. No odd one may take the window along.
        let drawn = std::panic::catch_unwind(|| draw(&text, dark, &colors, scale));
        drawn.unwrap_or_else(|_| Err("the program that draws it failed".into()))
    });
    cx.spawn(async move |cx| {
        let drawing = match work.await {
            Ok(picture) => Drawing::Done(picture),
            Err(why) => Drawing::Failed(why),
        };
        cx.update(|cx| {
            let known = &mut cx.default_global::<Drawings>().0;
            known.insert(key, (drawing, Instant::now()));
            cx.refresh_windows();
        });
    })
    .detach();
    Drawing::Busy
}

/// The look of a diagram as a theme of the library, from the colours of the window.
fn colors(cx: &App) -> String {
    let p = palette(cx);
    let hex = |color: Hsla| {
        let color = color.to_rgb();
        let part = |v: f32| (v * 255.).round() as u8;
        format!(
            "#{:02X}{:02X}{:02X}",
            part(color.r),
            part(color.g),
            part(color.b)
        )
    };
    serde_json::json!({
        "schema_version": 2,
        "extends": "studio",
        "seed": {
            "canvas": hex(p.card), "surface": hex(p.page), "ink": hex(p.text),
            "accent": hex(p.blue),
        },
    })
    .to_string()
}

fn draw(source: &str, dark: bool, theme: &str, scale: f32) -> Result<Drawn, String> {
    raster(&svg(source, dark, theme)?, scale)
}

/// An SVG as pixels, `scale` times as many as it asks for.
pub fn raster(svg: &str, scale: f32) -> Result<Drawn, String> {
    let options = usvg::Options {
        font_family: theme::SANS.into(),
        fontdb: fonts(),
        // It could name any file of this computer.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = scale.min(LARGEST_SIDE / width.max(height));
    let pixels = |side: f32| (side * scale).ceil().max(1.) as u32;
    let mut map = tiny_skia::Pixmap::new(pixels(width), pixels(height)).ok_or("it is too large")?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut map.as_mut());
    let mut bytes = Vec::with_capacity(map.data().len());
    for pixel in map.pixels() {
        // The window wants blue first.
        let color = pixel.demultiply();
        bytes.extend([color.blue(), color.green(), color.red(), color.alpha()]);
    }
    let pixels =
        image::RgbaImage::from_raw(map.width(), map.height(), bytes).ok_or("it is too large")?;
    let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
    Ok(Drawn {
        image,
        width,
        height,
    })
}

fn svg(source: &str, dark: bool, theme: &str) -> Result<String, String> {
    if source.len() > LARGEST_SOURCE {
        return Err("it is too long".into());
    }
    // A picture that is written down already.
    let start = source.trim_start();
    if start.starts_with("<svg") || start.starts_with("<?xml") || start.starts_with("<!") {
        return Ok(source.to_owned());
    }
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let theme = ThemeCompiler::new()
        .compile_json(theme.as_bytes(), Some(appearance))
        .map_err(|e| e.to_string())?;
    let request = SvgRequest::default().with_native_theme(ThemeSelection::compiled(theme));
    let request = RenderRequest::svg(source, OperationControl::new(), request);
    match Renderer::new().render(request) {
        Ok(RenderOutput::Svg(Some(svg))) => Ok(svg.svg().to_owned()),
        Ok(_) => Err("no kind of diagram was recognised".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// Ours first, those of the computer for signs ours do not have.
fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let load = || {
        let mut fonts = usvg::fontdb::Database::new();
        for font in theme::FONTS {
            fonts.load_font_data(font.to_vec());
        }
        fonts.load_system_fonts();
        fonts.set_sans_serif_family(theme::SANS);
        fonts.set_serif_family(theme::SANS);
        fonts.set_monospace_family(theme::MONO);
        Arc::new(fonts)
    };
    FONTS.get_or_init(load).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = r##"{ "schema_version": 2, "extends": "studio" }"##;

    #[::core::prelude::v1::test]
    fn common_diagrams_are_drawn() {
        for source in [
            "flowchart TD\n A[Start] -->|yes| B{Open?}\n B -.-> C[(Disk)]",
            "sequenceDiagram\n A->>+B: hello\n B-->>-A: bye",
            "classDiagram\n class Store { +root }\n Store --> Session",
            "stateDiagram-v2\n [*] --> Ready\n Ready --> [*]",
            "erDiagram\n A ||--o{ B : has",
            "pie\n \"a\" : 3\n \"b\" : 4",
        ] {
            let picture = draw(source, true, THEME, 2.).unwrap();
            assert!(picture.width > 40. && picture.height > 40., "{source}");
        }
        assert!(draw("flowchart LR; A[open", false, THEME, 1.).is_err());
        assert!(draw("just words", false, THEME, 1.).is_err());
    }
}
