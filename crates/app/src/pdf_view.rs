//! Pages of a PDF file, drawn as they scroll into view.

use crate::theme::palette;
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Width of a page at 100 %, and the steps to zoom in.
const WIDTH: f32 = 760.;
const ZOOM: [f32; 7] = [0.5, 0.75, 1., 1.25, 1.5, 2., 3.];
/// Pages that stay in memory, and how many bytes all of them may take.
const KEPT: usize = 12;
const MEMORY: usize = 300_000_000;
const LARGEST_SIDE: f32 = 8000.;

pub fn is_pdf(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

enum Page {
    /// With how it was before, which is shown until then.
    Busy(Option<Arc<RenderImage>>),
    /// With its width in pixels.
    Done(f32, Arc<RenderImage>),
    /// It is tried again for another width.
    Failed(f32),
}

impl Page {
    fn image(&self) -> Option<&Arc<RenderImage>> {
        match self {
            Page::Busy(image) => image.as_ref(),
            Page::Done(_, image) => Some(image),
            Page::Failed(_) => None,
        }
    }

    fn bytes(&self) -> usize {
        self.image()
            .and_then(|image| image.as_bytes(0))
            .map_or(0, <[u8]>::len)
    }
}

/// How high each page is for a width of one.
fn shapes(pdf: &Pdf) -> Vec<f32> {
    let shape = |(w, h): (f32, f32)| match w > 0. {
        true => (h / w).clamp(0.05, 20.),
        false => 1.4,
    };
    let pages = pdf.pages().iter();
    pages.map(|p| shape(p.render_dimensions())).collect()
}

/// The page to forget when there are too many: the one furthest away. Pages next to the one that
/// is drawn are likely on screen.
fn surplus(pages: impl Iterator<Item = usize>, near: usize) -> Option<usize> {
    let far = pages.filter(|at| at.abs_diff(near) > 1);
    far.max_by_key(|at| at.abs_diff(near))
}

pub struct PdfView {
    /// On this computer, for other programs.
    path: Option<PathBuf>,
    pdf: Arc<Pdf>,
    /// Height for a width of one.
    shapes: Vec<f32>,
    pages: HashMap<usize, Page>,
    /// `None` makes a page as wide as there is room for.
    zoom: Option<f32>,
    /// The width of the list when it was last drawn.
    seen: Pixels,
    list: ListState,
}

/// Reads the file. What is wrong with it is told in words for people.
pub fn open(bytes: Vec<u8>) -> Result<Arc<Pdf>, String> {
    // It can come from anywhere and be broken in any way.
    let read = catch_unwind(AssertUnwindSafe(|| {
        let pdf = Pdf::new(bytes)?;
        let _ = pdf.pages().len();
        Ok(Arc::new(pdf))
    }));
    match read {
        Ok(Ok(pdf)) if pdf.pages().is_empty() => Err("the PDF has no pages".into()),
        Ok(Ok(pdf)) => Ok(pdf),
        Ok(Err(LoadPdfError::Decryption(_))) => Err("the PDF is protected with a password".into()),
        Ok(Err(_)) | Err(_) => Err("the PDF is damaged".into()),
    }
}

fn draw(pdf: &Pdf, index: usize, width: f32) -> Option<Arc<RenderImage>> {
    let page = pdf.pages().get(index)?;
    let (w, h) = page.render_dimensions();
    let scale = (width / w).min(LARGEST_SIDE / w.max(h));
    let settings = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };
    let map = render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &settings,
    );
    let (width, height) = (map.width() as u32, map.height() as u32);
    let mut bytes = map.data_as_u8_slice().to_vec();
    // The window wants blue first. The page is opaque, so there is nothing else to do.
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let pixels = image::RgbaImage::from_raw(width, height, bytes)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

impl PdfView {
    pub fn new(path: Option<PathBuf>, pdf: Arc<Pdf>, cx: &mut Context<Self>) -> Self {
        let shapes = shapes(&pdf);
        cx.on_release(|this, cx| this.forget(cx)).detach();
        Self {
            list: ListState::new(shapes.len(), ListAlignment::Top, px(400.)),
            path,
            pdf,
            shapes,
            pages: HashMap::new(),
            zoom: None,
            seen: px(0.),
        }
    }

    fn forget(&mut self, cx: &mut App) {
        for (_, page) in self.pages.drain() {
            if let Some(image) = page.image() {
                cx.drop_image(image.clone(), None);
            }
        }
    }

    /// The file changed. It stays at the page it shows.
    pub fn set_pdf(&mut self, pdf: Arc<Pdf>, cx: &mut Context<Self>) {
        self.forget(cx);
        self.shapes = shapes(&pdf);
        self.pdf = pdf;
        let top = self.list.logical_scroll_top();
        self.list.reset(self.shapes.len());
        if top.item_ix < self.shapes.len() {
            self.list.scroll_to(top);
        }
        cx.notify();
    }

    /// Draws a page unless it is there in the right size.
    fn want(&mut self, index: usize, width: f32, cx: &mut Context<Self>) {
        match self.pages.get(&index) {
            Some(Page::Done(known, _)) if *known == width => return,
            Some(Page::Failed(known)) if *known == width => return,
            Some(Page::Busy(_)) => return,
            _ => {}
        }
        while self.pages.len() >= KEPT
            || self.pages.values().map(Page::bytes).sum::<usize>() > MEMORY
        {
            let known = self.pages.iter();
            let known = known.filter(|(_, page)| !matches!(page, Page::Busy(_)));
            let Some(at) = surplus(known.map(|(at, _)| *at), index) else {
                break;
            };
            let page = self.pages.remove(&at);
            if let Some(image) = page.as_ref().and_then(Page::image) {
                cx.drop_image(image.clone(), None);
            }
        }
        let old = self.pages.remove(&index);
        let old = old.and_then(|page| page.image().cloned());
        self.pages.insert(index, Page::Busy(old));
        let (pdf, of) = (self.pdf.clone(), self.pdf.clone());
        let work = cx.background_spawn(async move {
            let drawn = catch_unwind(AssertUnwindSafe(|| draw(&pdf, index, width)));
            drawn.ok().flatten()
        });
        cx.spawn(async move |this, cx| {
            let drawn = work.await;
            let _ = this.update(cx, |this, cx| {
                // Another file came meanwhile.
                if !Arc::ptr_eq(&this.pdf, &of) {
                    return;
                }
                let page = drawn.map_or(Page::Failed(width), |image| Page::Done(width, image));
                let old = this.pages.insert(index, page);
                if let Some(image) = old.as_ref().and_then(Page::image) {
                    cx.drop_image(image.clone(), None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn page(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let width = self.width();
        self.want(index, (width * window.scale_factor()).round(), cx);
        let height = width * self.shapes[index];
        let content = match self.pages.get(&index) {
            Some(Page::Done(_, image) | Page::Busy(Some(image))) => {
                img(ImageSource::Render(image.clone()))
                    .size_full()
                    .into_any_element()
            }
            Some(Page::Failed(_)) => h_flex()
                .size_full()
                .justify_center()
                .text_color(gpui_kit::black())
                .child("This page cannot be shown.")
                .into_any_element(),
            _ => div().into_any_element(),
        };
        h_flex()
            .w_full()
            .justify_center()
            .py_2()
            .child(
                div()
                    .id(("page", index))
                    .role(Role::Image)
                    .aria_label(format!("Page {}", index + 1))
                    .flex_none()
                    .w(px(width))
                    .h(px(height))
                    .bg(gpui_kit::white())
                    .border_1()
                    .border_color(p.line)
                    .child(content),
            )
            .into_any_element()
    }

    /// How wide a page is shown: as chosen, or as wide as there is room for.
    fn width(&self) -> f32 {
        match self.zoom {
            Some(zoom) => WIDTH * zoom,
            None if self.seen > px(0.) => (f32::from(self.seen) - 32.).clamp(160., WIDTH * 1.5),
            None => WIDTH,
        }
    }

    fn set_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        self.zoom = zoom;
        self.list.remeasure();
        cx.notify();
    }

    /// The list knows its size only once it was drawn.
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zoom.is_some() {
            return;
        }
        cx.on_next_frame(window, |this, _, cx| {
            let seen = this.list.viewport_bounds().size.width;
            if this.zoom.is_none() && seen != this.seen {
                this.seen = seen;
                this.list.remeasure();
                cx.notify();
            }
        });
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit(window, cx);
        let p = palette(cx);
        let now = self.list.logical_scroll_top().item_ix + 1;
        let (width, path) = (self.width(), self.path.clone());
        let fits = self.zoom.is_none();
        let zoom = width / WIDTH;
        let smaller = ZOOM.into_iter().rev().find(|z| *z < zoom - 0.01);
        let larger = ZOOM.into_iter().find(|z| *z > zoom + 0.01);
        let pages = list(
            self.list.clone(),
            cx.processor(|this, index, window, cx| this.page(index, window, cx)),
        );
        v_flex()
            .size_full()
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
                    .child(
                        div()
                            .flex_1()
                            .child(format!("Page {now} of {}", self.shapes.len())),
                    )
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
                            .tooltip("Fit to the width")
                            .disabled(fits)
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
                    .when_some(path, |bar, path| {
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
                    .id("pages")
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .bg(p.fill)
                    .child(
                        div()
                            .h_full()
                            .min_w_full()
                            .when(!fits, |this| this.w(px(width + 32.)))
                            .child(pages.size_full()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One page with one red square.
    fn small() -> Vec<u8> {
        let content = "1 0 0 rg 0 0 100 100 re f";
        let parts = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>".into(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut file = String::from("%PDF-1.4\n");
        let mut starts = vec![];
        for (index, part) in parts.iter().enumerate() {
            starts.push(file.len());
            file += &format!("{} 0 obj\n{part}\nendobj\n", index + 1);
        }
        let table = file.len();
        file += "xref\n0 5\n0000000000 65535 f \n";
        for start in starts {
            file += &format!("{start:010} 00000 n \n");
        }
        file += &format!("trailer << /Size 5 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF");
        file.into_bytes()
    }

    #[::core::prelude::v1::test]
    fn the_pages_around_stay() {
        assert_eq!(surplus([1, 2, 3, 9].into_iter(), 3), Some(9));
        assert_eq!(surplus([1, 2, 3, 4].into_iter(), 3), Some(1));
        assert_eq!(surplus([2, 3, 4].into_iter(), 3), None);
    }

    #[::core::prelude::v1::test]
    fn a_page_is_drawn() {
        let pdf = open(small()).unwrap();
        assert_eq!(pdf.pages().len(), 1);
        let image = draw(&pdf, 0, 400.).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (400, 200));
        let bytes = image.as_bytes(0).unwrap();
        // Blue first: red on the left, white on the right.
        assert_eq!(bytes[..4], [0, 0, 255, 255]);
        assert_eq!(bytes[399 * 4..400 * 4], [255, 255, 255, 255]);
        assert!(draw(&pdf, 1, 400.).is_none());
        assert!(open(b"not a pdf".to_vec()).is_err());
    }
}
