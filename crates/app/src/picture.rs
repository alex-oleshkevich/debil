//! Pictures: a view with zoom, and copying and saving them from anywhere.

use crate::model::{Model, ModelEvent};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::Level;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::text::{MarkdownNode, TextView, markdown_ast::Node};
use gpui_kit::component::{
    Disableable as _, ElementExt as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Something that can be copied and saved as a picture.
#[derive(Clone)]
pub enum Source {
    File(PathBuf),
    /// The content of a file with this name, which may be on another computer.
    Held(Arc<Image>, String),
    /// Drawn by the app, with blue first.
    Drawn(Drawn),
}

#[derive(Clone)]
pub struct Drawn {
    pub image: Arc<RenderImage>,
    /// How large it is meant to be shown. It has more pixels than that.
    pub width: f32,
    pub height: f32,
}

impl Drawn {
    fn png(&self) -> Result<Vec<u8>, String> {
        let size = self.image.size(0);
        let mut bytes = self.image.as_bytes(0).unwrap_or_default().to_vec();
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)
            .ok_or("the picture is incomplete".into())
            .and_then(|pixels| encode(pixels.into()))
    }
}

fn encode(picture: image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut png = Cursor::new(Vec::new());
    picture
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png.into_inner())
}

/// Any picture as PNG, which every program takes.
fn to_png(bytes: Vec<u8>, is_svg: bool) -> Result<Vec<u8>, String> {
    if bytes.starts_with(b"\x89PNG") {
        return Ok(bytes);
    }
    if is_svg {
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        return crate::diagram::raster(&text, 2.)?.png();
    }
    encode(image::load_from_memory(&bytes).map_err(|e| e.to_string())?)
}

impl Source {
    fn png(&self) -> Result<Vec<u8>, String> {
        match self {
            Source::File(path) => {
                let is_svg = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
                to_png(self.bytes()?, is_svg).map_err(|e| format!("{}: {e}", path.display()))
            }
            Source::Held(image, _) => {
                to_png(image.bytes().to_vec(), image.format() == ImageFormat::Svg)
            }
            Source::Drawn(drawn) => drawn.png(),
        }
    }

    /// What is written when it is saved: a file as it is.
    fn bytes(&self) -> Result<Vec<u8>, String> {
        match self {
            Source::File(path) => {
                let read = |path: PathBuf| Ok(std::fs::read(path)?);
                let bytes = debil_core::host::picture(path).and_then(read);
                bytes.map_err(|e| format!("{}: {e:#}", path.display()))
            }
            Source::Held(image, _) => Ok(image.bytes().to_vec()),
            Source::Drawn(drawn) => drawn.png(),
        }
    }

    fn name(&self) -> String {
        match self {
            Source::File(path) => path
                .file_name()
                .map_or("picture.png".into(), |n| n.to_string_lossy().into_owned()),
            Source::Held(_, name) => name.clone(),
            Source::Drawn(_) => "diagram.png".into(),
        }
    }

    fn image(&self) -> ImageSource {
        match self {
            Source::File(path) => file(path),
            Source::Held(image, _) => image.clone().into(),
            Source::Drawn(drawn) => ImageSource::Render(drawn.image.clone()),
        }
    }

    /// Unknown until the file is read.
    fn size(&self, window: &mut Window, cx: &mut App) -> Option<Size<f32>> {
        match self {
            Source::File(path) => {
                let image = load(path, window, cx)?.ok()?;
                Some(image.size(0).map(|side| side.0 as f32))
            }
            Source::Held(image, _) => {
                let image = image.clone().use_render_image(window, cx)?;
                Some(image.size(0).map(|side| side.0 as f32))
            }
            Source::Drawn(drawn) => Some(size(drawn.width, drawn.height)),
        }
    }
}

/// The file on this computer with a picture from another one.
enum Nearby {}

impl Asset for Nearby {
    type Source = PathBuf;
    type Output = Option<PathBuf>;

    fn load(path: PathBuf, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_spawn(async move {
            let file = debil_core::host::picture(&path);
            file.inspect_err(|e| log::warn!("{}: {e:#}", path.display())).ok()
        })
    }
}

/// `None` while it is loading, or while its computer is away.
fn load(
    path: &Path,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let file = match debil_core::host::picture_by_now(path) {
        Some(file) => file,
        // Nobody is asked for a password because of a picture.
        None if debil_core::host::of(path)?.is_connected() => {
            window.use_asset::<Nearby>(&path.to_owned(), cx)??
        }
        None => return None,
    };
    window.use_asset::<ImgResourceLoader>(&Resource::from(file), cx)
}

/// A picture in a file, which may be on another computer.
pub fn file(path: &Path) -> ImageSource {
    if debil_core::host::of(path).is_none() {
        return path.to_owned().into();
    }
    let path = path.to_owned();
    ImageSource::Custom(Arc::new(move |window, cx| load(&path, window, cx)))
}

/// Lets places without a model say what went wrong.
struct Told(WeakEntity<Model>);

impl Global for Told {}

pub fn init(model: &Entity<Model>, cx: &mut App) {
    cx.set_global(Told(model.downgrade()));
}

fn tell(level: Level, text: String, cx: &mut App) {
    let model = cx.global::<Told>().0.clone();
    let _ = model.update(cx, |_, cx| cx.emit(ModelEvent::Message(level, text)));
}

pub fn menu(menu: PopupMenu, source: Source) -> PopupMenu {
    let save_it = source.clone();
    menu.item(
        PopupMenuItem::new("Copy picture")
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| copy(source.clone(), cx)),
    )
    .item(
        PopupMenuItem::new("Save picture as…")
            .icon(IconName::Download)
            .on_click(move |_, window, cx| save(save_it.clone(), window, cx)),
    )
}

fn copy(source: Source, cx: &mut App) {
    let work = cx.background_spawn(async move { source.png() });
    cx.spawn(async move |cx| {
        let png = work.await;
        cx.update(|cx| match png {
            Ok(png) => offer(png, cx),
            Err(error) => not_copied(&error, cx),
        });
    })
    .detach();
}

fn not_copied(error: &str, cx: &mut App) {
    let text = format!("The picture was not copied: {error}");
    tell(Level::Error, text, cx);
}

#[cfg(not(target_os = "linux"))]
fn offer(png: Vec<u8>, cx: &mut App) {
    let image = Image::from_bytes(ImageFormat::Png, png);
    cx.write_to_clipboard(ClipboardItem::new_image(&image));
}

/// GPUI gives only text to other programs on Linux.
#[cfg(target_os = "linux")]
fn offer(png: Vec<u8>, cx: &mut App) {
    use arboard::SetExtLinux as _;
    let (failed, failure) = tokio::sync::oneshot::channel();
    // Whoever offers something has to stay until somebody else copies.
    std::thread::spawn(move || {
        let give = || -> Result<(), String> {
            let pixels = image::load_from_memory(&png).map_err(|e| e.to_string())?;
            let pixels = pixels.into_rgba8();
            let image = arboard::ImageData {
                width: pixels.width() as usize,
                height: pixels.height() as usize,
                bytes: pixels.into_raw().into(),
            };
            let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
            let set = clipboard.set().wait().image(image);
            set.map_err(|e| e.to_string())
        };
        if let Err(error) = give() {
            let _ = failed.send(error);
        }
    });
    cx.spawn(async move |cx| {
        if let Ok(error) = failure.await {
            cx.update(|cx| not_copied(&error, cx));
        }
    })
    .detach();
}

fn save(source: Source, window: &mut Window, cx: &mut App) {
    let name = source.name();
    save_as(name, window, cx, move || source.bytes());
}

/// Asks for a place and writes there what `content` makes.
pub fn save_as(
    name: String,
    window: &mut Window,
    cx: &mut App,
    content: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
) {
    let folder = downloads();
    let asked = cx.prompt_for_new_path(&folder, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let path = match asked.await {
                Ok(Ok(Some(path))) => path,
                // Without a dialog service, such as on a bare window manager.
                Ok(Err(_)) => free(&folder, &name),
                _ => return,
            };
            let to = path.clone();
            let work = cx.background_spawn(async move {
                std::fs::write(&to, content()?).map_err(|e| format!("{}: {e}", to.display()))
            });
            let done = work.await;
            let _ = cx.update(|_, cx| match done {
                Ok(()) => tell(Level::Info, format!("Saved as {}", path.display()), cx),
                Err(error) => tell(Level::Error, format!("Nothing was saved: {error}"), cx),
            });
        })
        .detach();
}

fn downloads() -> PathBuf {
    let home = debil_core::config::home();
    let folder = home.join("Downloads");
    if folder.is_dir() { folder } else { home }
}

/// A name in `folder` that nothing has yet.
fn free(folder: &Path, name: &str) -> PathBuf {
    let (stem, ending) = name.rsplit_once('.').unwrap_or((name, "png"));
    let mut names = std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{stem}-{n}.{ending}")))
        .map(|name| folder.join(name));
    names.find(|path| !path.exists()).expect("there is no end")
}

/// Pictures that stand alone in a text can be opened, copied and saved.
pub fn with_menus(view: TextView, cwd: PathBuf) -> TextView {
    const NAME: &str = "picture";
    view.markdown_block_parser(|node, _| {
        let Node::Paragraph(paragraph) = node else {
            return None;
        };
        let [Node::Image(picture)] = paragraph.children.as_slice() else {
            return None;
        };
        Some(
            MarkdownNode::new(NAME, ())
                .text(picture.url.clone())
                .markdown(format!("![{}]({})", picture.alt, picture.url))
                .accessibility_label(picture.alt.clone()),
        )
    })
    .markdown_block_renderer(NAME, move |node, _, cx| {
        let place = node.source_range().map_or(0, |range| range.start);
        match local_picture(node.as_text(), &cwd) {
            Some(path) => {
                let image = img(path.clone()).max_w_full();
                with_menu(("picture", place), image, Source::File(path), cx)
            }
            None => img("icons/image-off.svg").size_4().into_any_element(),
        }
    })
}

/// A picture that opens with a click and shows the menu on a right-click.
pub fn with_menu(id: impl Into<ElementId>, image: Img, source: Source, cx: &App) -> AnyElement {
    let (p, large) = (palette(cx), source.clone());
    div()
        .id(id)
        .role(Role::Button)
        .tab_index(0)
        .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
        .aria_label("Picture, show it large")
        .cursor_pointer()
        .child(image)
        // The keyboard stays in the message box.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .keep_text_selection("picture-press")
        .on_click(move |_, window, cx| {
            let source = large.clone();
            // The text around it still handles the same click, and takes the keyboard.
            window.defer(cx, move |window, cx| enlarge(source, window, cx));
        })
        .context_menu(move |this, _, _| menu(this, source.clone()))
        .into_any_element()
}

pub fn enlarge(source: Source, window: &mut Window, cx: &mut App) {
    let room = window.viewport_size().map(|side| side * 0.9);
    let title = SharedString::from(visible(&source.name()));
    let view = cx.new(|cx| PictureView::new(source, None, cx));
    let focus = view.focus_handle(cx);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(room.width)
            .child(div().h(room.height - px(140.)).child(view.clone()))
    });
    // After that: the dialog gives the focus back to what had it when it was opened.
    focus.focus(window, cx);
}

const ZOOM: [f32; 11] = [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 5., 8.];

pub struct PictureView {
    source: Source,
    /// The file, for other programs.
    path: Option<PathBuf>,
    /// `None` shows all of it.
    zoom: Option<f32>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl Focusable for PictureView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PictureView {
    pub fn new(source: Source, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        Self {
            source,
            path,
            zoom: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// The zoom at which all of it can be seen. A drawing has pixels to spare.
    fn fit(&self, size: Size<f32>) -> f32 {
        let room = self.scroll.bounds().size.map(|side| f32::from(side) - 32.);
        if room.width <= 0. || room.height <= 0. {
            return 1.;
        }
        let most = match self.source {
            Source::File(_) | Source::Held(..) => 1.,
            Source::Drawn(_) => 1.5,
        };
        (room.width / size.width.max(1.))
            .min(room.height / size.height.max(1.))
            .min(most)
    }

    /// Shows the same file as it is now.
    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if let (Source::Held(old, _), Source::Held(new, _)) = (&self.source, &source)
            && old.id() != new.id()
        {
            old.clone().remove_asset(cx);
        }
        self.source = source;
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        self.zoom = zoom;
        cx.notify();
    }
}

impl Render for PictureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let size = self.source.size(window, cx);
        let zoom = self
            .zoom
            .unwrap_or_else(|| size.map_or(1., |size| self.fit(size)));
        if self.zoom.is_none() {
            // The room is known once it was drawn, and changes with the window.
            let seen = self.scroll.bounds().size;
            cx.on_next_frame(window, move |this, _, cx| {
                if this.scroll.bounds().size != seen {
                    cx.notify();
                }
            });
        }
        let smaller = ZOOM.into_iter().rev().find(|z| *z < zoom - 0.01);
        let larger = ZOOM.into_iter().find(|z| *z > zoom + 0.01);
        let (copied, saved, shown) = (
            self.source.clone(),
            self.source.clone(),
            self.source.clone(),
        );
        let image = img(self.source.image()).with_fallback(move || {
            div()
                .text_color(p.soft)
                .child("This picture cannot be shown.")
                .into_any_element()
        });
        let image = match size {
            Some(size) => image
                .flex_none()
                .w(px(size.width * zoom))
                .h(px(size.height * zoom)),
            None => image,
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.secondary(cx) {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "-" if smaller.is_some() => this.set_zoom(smaller, cx),
                    "=" | "+" if larger.is_some() => this.set_zoom(larger, cx),
                    "0" => this.set_zoom(None, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(30.))
                    .px_3()
                    .gap_1()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(p.soft)
                    .border_b_1()
                    .border_color(p.line)
                    .child(div().flex_1().children(
                        size.map(|size| format!("{:.0} × {:.0}", size.width, size.height)),
                    ))
                    .child(
                        quiet("smaller", cx)
                            .xsmall()
                            .icon(IconName::Minus)
                            .tooltip("Smaller")
                            .disabled(smaller.is_none())
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.set_zoom(smaller, cx)),
                            ),
                    )
                    .child(
                        quiet("fit", cx)
                            .xsmall()
                            .label(format!("{:.0} %", zoom * 100.))
                            .tooltip("Show all of it")
                            .disabled(self.zoom.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.set_zoom(None, cx))),
                    )
                    .child(
                        quiet("larger", cx)
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("Larger")
                            .disabled(larger.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(larger, cx))),
                    )
                    .child(
                        quiet("copy-picture", cx)
                            .xsmall()
                            .icon(IconName::Copy)
                            .tooltip("Copy picture")
                            .on_click(move |_, _, cx| copy(copied.clone(), cx)),
                    )
                    .child(
                        quiet("save-picture", cx)
                            .xsmall()
                            .icon(IconName::Download)
                            .tooltip("Save picture as…")
                            .on_click(move |_, window, cx| save(saved.clone(), window, cx)),
                    )
                    .when_some(self.path.clone(), |bar, path| {
                        bar.child(
                            quiet("open-outside", cx)
                                .xsmall()
                                .icon(IconName::ExternalLink)
                                .tooltip("Open in another program")
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                        )
                    }),
            )
            .child(
                div()
                    .id("picture")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .on_click(cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
                    .child(
                        h_flex()
                            .min_w_full()
                            .min_h_full()
                            .w(px(size.map_or(0., |size| size.width * zoom + 32.)))
                            .flex_none()
                            .p_4()
                            .justify_center()
                            .child(image),
                    )
                    .context_menu(move |this, _, _| menu(this, shown.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn pictures_are_copied_as_png() {
        let mut bmp = Cursor::new(Vec::new());
        let red = image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255]));
        red.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let png = image::load_from_memory(&to_png(bmp.into_inner(), false).unwrap()).unwrap();
        assert_eq!((png.width(), png.height()), (3, 2));
        assert_eq!(png.to_rgba8().get_pixel(0, 0).0, [255, 0, 0, 255]);

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#f00"/></svg>"##;
        let png = image::load_from_memory(&to_png(svg.into(), true).unwrap()).unwrap();
        assert_eq!(png.to_rgba8().get_pixel(4, 4).0, [255, 0, 0, 255]);

        assert!(to_png(b"no picture".to_vec(), false).is_err());
    }

    #[::core::prelude::v1::test]
    fn a_saved_file_never_takes_a_name_in_use() {
        let dir = std::env::temp_dir().join(format!("debil-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free(&dir, "a.png"), dir.join("a.png"));
        std::fs::write(dir.join("a.png"), "").unwrap();
        assert_eq!(free(&dir, "a.png"), dir.join("a-2.png"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
