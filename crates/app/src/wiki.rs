//! A short wiki for a project, written by the default agent.

use crate::model::{Fetch, Model, ago};
use crate::session_view::{link_files, linked_place};
use crate::theme::palette;
use crate::ui::*;
use debil_core::assist::Page;
use debil_core::server::Ask;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Shows a place of the project in `dir`.
pub type OpenLink = Arc<dyn Fn(&Path, (PathBuf, Option<u32>), &mut Window, &mut App) + Send + Sync>;

pub struct WikiView {
    model: Entity<Model>,
    open: OpenLink,
    /// The project the wiki belongs to.
    dir: Option<PathBuf>,
    /// Where its files are read, which may be a worktree of it.
    base: PathBuf,
    page: usize,
    _observe: Subscription,
}

impl WikiView {
    pub fn new(model: Entity<Model>, open: OpenLink, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            model,
            open,
            dir: None,
            base: PathBuf::new(),
            page: 0,
            _observe: observe,
        }
    }

    fn set_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.set_place(dir.clone(), dir, cx);
    }

    pub fn set_place(&mut self, dir: PathBuf, base: PathBuf, cx: &mut Context<Self>) {
        self.base = base;
        if self.dir.as_ref() != Some(&dir) {
            self.page = 0;
        }
        self.model.update(cx, |model, _| {
            model.tell(Ask::AddSpace(dir.clone()));
            model.load_wiki(&dir)
        });
        self.dir = Some(dir);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let first = model.spaces.first().map(|s| s.dir.clone());
        if let Some(dir) = self.dir.clone().or(model.draft.dir.clone()).or(first) {
            self.set_dir(dir, cx);
        }
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self.dir.clone() {
            self.page = 0;
            self.model.update(cx, |model, cx| model.make_wiki(dir, cx));
        }
    }
}

impl Render for WikiView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let model = self.model.read(cx);
        let spaces = model.spaces.clone();
        let state = self
            .dir
            .as_ref()
            .and_then(|dir| model.wikis.get(dir))
            .cloned()
            .unwrap_or_default();
        let done = matches!(state, Fetch::Done(_));
        let view = cx.weak_entity();
        let pick: Pick<PathBuf> = Rc::new(move |dir, _, cx| {
            let _ = view.update(cx, |this, cx| this.set_dir(dir, cx));
        });
        let content = match state {
            Fetch::Loading => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(working_mark(px(20.), p.text))
                .child("Reading the code and writing the wiki")
                .child(quiet("stop-wiki", cx).label("Cancel").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(dir) = this.dir.clone() {
                            this.model.update(cx, |model, cx| model.stop_wiki(&dir, cx));
                        }
                    },
                )))
                .into_any_element(),
            Fetch::Idle | Fetch::Failed(_) => {
                let text = match &state {
                    Fetch::Failed(error) => visible(error),
                    _ => "The default agent reads this project and writes pages about its parts, how they fit together and how to run it.".into(),
                };
                let (title, button) = match &state {
                    Fetch::Failed(_) => ("The wiki was not written", "Try again"),
                    _ => ("No wiki yet", "Write wiki"),
                };
                v_flex()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .child(blank(IconName::BookOpen, title, text, cx).h_auto()),
                    )
                    .when(self.dir.is_some(), |this| {
                        this.child(
                            solid("write", cx)
                                .label(button)
                                .on_click(cx.listener(|this, _, _, cx| this.write(cx))),
                        )
                    })
                    .into_any_element()
            }
            Fetch::Done(wiki) => {
                let page = wiki.pages.get(self.page).or(wiki.pages.first()).cloned();
                let titles = wiki.pages.iter().enumerate().map(|(n, page)| {
                    div()
                        .id(("wiki-page", n))
                        .role(Role::Button)
                        .tab_index(0)
                        .focus_visible(move |style| style.bg(p.blue.opacity(0.16)))
                        .aria_label(page.title.clone())
                        .test_support()
                        .px_3()
                        .py(px(5.))
                        .rounded(px(6.))
                        .truncate()
                        .when(n == self.page, |this| this.bg(p.fill_hover))
                        .hover(|style| style.bg(p.fill))
                        .child(visible(&page.title))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.page = n;
                            cx.notify();
                        }))
                });
                let mut written = format!("Written {}", ago(wiki.created));
                if !wiki.commit.is_empty() {
                    let commit: String = wiki.commit.chars().take(8).collect();
                    written.push_str(&format!(" at {commit}"));
                }
                let (open, dir) = (self.open.clone(), self.base.clone());
                h_flex()
                    .size_full()
                    .items_start()
                    .child(
                        v_flex()
                            .id("wiki-pages")
                            .flex_none()
                            .w(px(220.))
                            .h_full()
                            .overflow_y_scroll()
                            .p_2()
                            .gap_px()
                            .children(titles)
                            .child(
                                div()
                                    .p_3()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(p.faint)
                                    .child(written),
                            ),
                    )
                    .child(
                        div()
                            .id(("wiki-text", self.page))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .children(page.map(|page| {
                                v_flex()
                                    .w_full()
                                    .max_w(px(760.))
                                    .mx_auto()
                                    .p_6()
                                    .gap_4()
                                    .child(
                                        div()
                                            .text_size(crate::theme::scaled(22.))
                                            .line_height(px(30.))
                                            .font_semibold()
                                            .child(visible(&page.title)),
                                    )
                                    .child(
                                        markdown(
                                            ("wiki", self.page),
                                            link_files(without_title(&page), &dir),
                                        )
                                        .on_link_click(
                                            move |url, click, window, cx| {
                                                if click.is_right_click() {
                                                    return;
                                                }
                                                if is_web_link(url) {
                                                    return cx.open_url(url);
                                                }
                                                if let Some((path, line)) = linked_place(url, &dir)
                                                    .filter(|p| {
                                                        debil_core::rules::inside(&dir, &p.0)
                                                    })
                                                {
                                                    open(&dir, (path, line), window, cx);
                                                }
                                            },
                                        ),
                                    )
                            })),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .child(
                page_header("Wiki", cx)
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .xsmall()
                            .text_color(p.faint),
                    )
                    .child(dir_button(
                        "wiki-dir",
                        &spaces,
                        self.dir.as_deref(),
                        pick,
                        cx,
                    ))
                    .child(div().flex_1())
                    .when(done, |this| {
                        this.child(
                            quiet("rewrite", cx)
                                .icon(IconName::RefreshCw)
                                .label("Write again")
                                .on_click(cx.listener(|this, _, _, cx| this.write(cx))),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}

/// Models like to begin a page with its title, which already stands above it.
fn without_title(page: &Page) -> &str {
    let text = page.content.trim_start();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let heading = (first.starts_with('#')).then(|| first.trim_matches(['#', ' ', '\r']));
    match heading {
        Some(title) if title.eq_ignore_ascii_case(page.title.trim()) => rest,
        _ => &page.content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_title_stands_there_once() {
        let page = |content: &str| Page {
            title: "Overview".into(),
            content: content.into(),
        };
        assert_eq!(without_title(&page("# Overview\n\nText")), "\nText");
        assert_eq!(without_title(&page("## Other\nText")), "## Other\nText");
        assert_eq!(without_title(&page("Overview\nText")), "Overview\nText");
    }
}
