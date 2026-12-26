//! The list of changed files beside the diff.

use super::Review;
use super::kit::Palette;
use crate::theme::scaled;
use crate::ui::{counts, tip, visible};
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::DiffFileStatus;
use gpui_kit::component::{Icon, Sizable as _, h_flex, scroll::ScrollableElement as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

enum Row {
    Folder(SharedString),
    /// By its number in the diff.
    File(usize),
}

/// The files with their folders above them, in the order of the diff.
fn rows<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<Row> {
    let (mut rows, mut last) = (Vec::new(), None);
    for (ix, path) in paths.enumerate() {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        if last != Some(folder) && !folder.is_empty() {
            rows.push(Row::Folder(visible(folder).into()));
        }
        last = Some(folder);
        rows.push(Row::File(ix));
    }
    rows
}

pub fn file_list(
    review: &Review,
    active: Option<&SharedString>,
    scroll: &UniformListScrollHandle,
    cx: &App,
    open: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let palette = Palette::of(cx);
    let rows = rows(review.files.iter().map(|file| &*file.path));
    let (count, open) = (rows.len(), Rc::new(open));
    let (review, active) = (review.clone(), active.cloned());
    let list = uniform_list("changed-files", count, move |range, _, cx| {
        let row = |row: &Row| match row {
            Row::Folder(folder) => h_flex()
                .h(px(26.))
                .px_3()
                .text_size(scaled(12.))
                .text_color(palette.faint)
                .child(div().min_w_0().truncate().child(folder.clone()))
                .into_any_element(),
            Row::File(ix) => {
                let file = &review.files[*ix];
                let name = file.path.rsplit_once('/').map_or(&*file.path, |(_, name)| name);
                let viewed = review.viewed.contains(&file.path);
                let (icon, color) = match file.status() {
                    DiffFileStatus::Added => (IconName::FilePlus, palette.add),
                    DiffFileStatus::Deleted => (IconName::FileMinus, palette.error),
                    DiffFileStatus::Renamed => (IconName::FileSymlink, palette.accent),
                    _ => (IconName::FileDiff, palette.modified),
                };
                let staged = review.staged.get(&*file.path).map(|whole| match whole {
                    true => ("staged-all", IconName::CircleCheck, "Staged"),
                    false => ("staged-part", IconName::CircleDot, "A part of it is staged"),
                });
                let path = &file.path;
                let notes = review.drafts.iter().map(|draft| draft.anchor.place());
                let notes = notes.flatten().filter(|at| *at.path == **path).count()
                    + (review.threads.iter())
                        .filter(|thread| thread.is_open())
                        .filter_map(|thread| thread.anchor.as_ref()?.place())
                        .filter(|at| *at.path == **path)
                        .count();
                let (open, target) = (open.clone(), path.clone());
                h_flex()
                    .id(SharedString::from(format!("file-{path}")))
                    .w_full()
                    .role(Role::Button)
                    .aria_label(format!("Go to {name}"))
                    .h(px(26.))
                    .pl_4()
                    .pr_2()
                    .gap_1p5()
                    .text_size(scaled(13.))
                    .hover(|this| this.bg(palette.hover))
                    .when(active.as_deref() == Some(&**path), |this| {
                        this.bg(palette.hover).font_weight(FontWeight::MEDIUM)
                    })
                    .child(Icon::new(icon).xsmall().text_color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(viewed, |this| this.text_color(palette.faint))
                            .child(visible(name)),
                    )
                    .when(notes > 0, |this| {
                        this.child(
                            h_flex()
                                .flex_none()
                                .gap_0p5()
                                .text_color(palette.modified)
                                .text_size(scaled(12.))
                                .child(Icon::new(IconName::MessageSquare).xsmall())
                                .child(notes.to_string()),
                        )
                    })
                    .children(staged.map(|(name, icon, text)| {
                        div()
                            .id(name)
                            .flex_none()
                            .tooltip(tip(text))
                            .child(Icon::new(icon).xsmall().text_color(palette.add))
                    }))
                    .child(match viewed {
                        true => Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(palette.faint)
                            .into_any_element(),
                        false => counts(file.added, file.removed, cx)
                            .flex_none()
                            .into_any_element(),
                    })
                    .tooltip(tip(visible(path)))
                    .on_click(move |_, window, cx| open(&target, window, cx))
                    .test_support()
                    .into_any_element()
            }
        };
        range.map(|ix| row(&rows[ix])).collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .size_full();
    div()
        .relative()
        .flex_none()
        .w(px(240.))
        .h_full()
        .border_r_1()
        .border_color(palette.line)
        .bg(palette.panel)
        .pt_1()
        .child(list)
        .vertical_scrollbar(scroll)
        .into_any_element()
}

/// The row of a file, to bring it into view.
pub fn row_of(review: &Review, path: &str) -> Option<usize> {
    let rows = rows(review.files.iter().map(|file| &*file.path));
    let is = |row: &Row| matches!(row, Row::File(ix) if *review.files[*ix].path == *path);
    rows.iter().position(is)
}
