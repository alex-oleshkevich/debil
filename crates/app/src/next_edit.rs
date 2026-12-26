//! Tab also offers the next edit somewhere else in the file, once typing pauses.

use crate::editor::EditorView;
use crate::theme::palette;
use crate::ui::*;
use debil_core::config::Pace;
use debil_core::{assist, diff};
use gpui_kit::component::input::{RangeDecoration, RangeDecorationStyle};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct NextEdit {
    path: PathBuf,
    /// The text it was made for.
    text: String,
    range: Range<usize>,
    new: String,
    line: usize,
    diff: String,
}

impl NextEdit {
    pub fn new(
        name: &str,
        path: PathBuf,
        text: String,
        (range, new): (Range<usize>, String),
    ) -> Self {
        let mut changed = text.clone();
        changed.replace_range(range.clone(), &new);
        let diff = diff::file_diff(name, Some(&text), Some(&changed));
        // The card names the line, and the end of the file does not matter here.
        let noise = |line: &&str| !line.starts_with("@@") && !line.starts_with('\\');
        let diff: Vec<_> = diff.lines().filter(noise).collect();
        Self {
            line: text[..range.start].matches('\n').count() + 1,
            diff: diff.join("\n"),
            path,
            text,
            range,
            new,
        }
    }
}

impl EditorView {
    /// Forgets the offer and looks for another one when nothing more is typed.
    pub fn typed(&mut self, index: usize, cx: &mut Context<Self>) {
        self.drop_next(cx);
        let file = &mut self.open[index];
        let editor = file.editor.clone();
        file.at = (editor.read(cx).cursor(), editor.read(cx).text().len());
        // New code that waits for a decision comes first.
        if index != self.active || file.private.get() || file.rewrite.is_some() {
            return;
        }
        let model = self.model.read(cx);
        if !model.tab_on() || !model.settings.tab_jump {
            return;
        }
        // Long enough not to ask in the middle of a word.
        let pause = Duration::from_millis(match model.settings.tab_pace {
            Pace::Eager => 400,
            Pace::Normal => 900,
            Pace::Calm => 2500,
        });
        let path = file.path.clone();
        self.next_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let asked = this.update(cx, |this, cx| {
                let file = this.open.iter().find(|f| f.path == path)?;
                let text = editor.read(cx).value().to_string();
                let cursor = editor.read(cx).cursor();
                let name = this.short(&path);
                if text == file.before {
                    return None;
                }
                let edits = diff::file_diff(&name, Some(&file.before), Some(&text));
                let context = this.model.read(cx).tab_context(&path, cx);
                let prompt = assist::next_edit(&name, &edits, &text, cursor, &context);
                // An answer repeats whole lines twice.
                let answer = this.model.update(cx, |model, _| model.tab(prompt, 1500))?;
                Some((answer, text, cursor, name))
            });
            let Ok(Some((answer, text, cursor, name))) = asked else {
                return;
            };
            let answer = match answer.await {
                Ok(Ok(answer)) => answer,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.model
                            .update(cx, |model, cx| model.tab_failed(&error, cx))
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some((range, new)) = assist::found_edit(&answer, &text, cursor) else {
                return;
            };
            let next = NextEdit::new(&name, path, text, (range, new));
            let _ = this.update(cx, |this, cx| this.offer(next, cx));
        });
    }

    pub fn offer(&mut self, next: NextEdit, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active).filter(|f| f.path == next.path) else {
            return;
        };
        if file.editor.read(cx).value() != next.text {
            return;
        }
        let color = palette(cx).orange.opacity(0.18);
        let mark = RangeDecoration::new(next.range.clone())
            .with_style(RangeDecorationStyle::Fill)
            .with_color(color);
        file.mark.set(vec![mark], cx);
        self.next = Some(next);
        cx.notify();
    }

    pub fn drop_next(&mut self, cx: &mut Context<Self>) {
        self.next_task = Task::ready(());
        if let Some(next) = self.next.take() {
            if let Some(file) = self.open.iter().find(|f| f.path == next.path) {
                file.mark.clear(cx);
            }
            cx.notify();
        }
    }

    /// The cursor went somewhere else, or the text changed. What was found for the old place is
    /// of no use there.
    pub fn moved(&mut self, path: &Path, here: (usize, usize), cx: &mut Context<Self>) {
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return;
        };
        let file = &mut self.open[index];
        if std::mem::replace(&mut file.at, here) == here {
            return;
        }
        let mut grey = file.inline.borrow_mut();
        if grey.as_ref().is_some_and(|g| g.at != here) {
            *grey = None;
        }
        drop(grey);
        if index == self.active {
            self.drop_next(cx);
        }
    }

    /// Whether the cursor is where the next edit goes.
    fn at_next(&self, cx: &App) -> bool {
        let (Some(next), Some(file)) = (&self.next, self.open.get(self.active)) else {
            return false;
        };
        let cursor = file.editor.read(cx).cursor();
        let line = |at: usize| next.text.get(..at).map(|t| t.matches('\n').count());
        let lines = line(next.range.start)..=line(next.range.end);
        lines.contains(&line(cursor))
    }

    /// The row of the next edit, and what Tab does about it.
    pub fn next_note(&self, cx: &App) -> Option<(usize, SharedString)> {
        let next = self.next.as_ref()?;
        let file = self.open.get(self.active)?;
        let text = match self.at_next(cx) {
            true => "Tab to accept",
            false => "Tab to jump here",
        };
        (next.path == file.path).then(|| (next.line - 1, text.into()))
    }

    /// Whether Tab takes the edit that is offered. Grey text at the cursor comes first.
    pub fn can_take(&self, cx: &App) -> bool {
        let (Some(next), Some(file)) = (&self.next, self.open.get(self.active)) else {
            return false;
        };
        let editor = file.editor.read(cx);
        let here = (editor.cursor(), editor.text().len());
        next.path == file.path && file.inline.borrow().as_ref().map(|g| g.at) != Some(here)
    }

    /// Goes to the place of the edit first. Once the cursor is there it makes the edit.
    pub fn take_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let there = self.at_next(cx);
        let Some(file) = self.open.get_mut(self.active) else {
            return;
        };
        if let Some(next) = self.next.as_ref().filter(|_| !there) {
            let at = next.range.start;
            file.at = (at, next.text.len());
            file.editor
                .update(cx, |editor, cx| editor.set_selected_range(at..at, cx));
            return cx.notify();
        }
        let Some(next) = self.next.take() else { return };
        file.mark.clear(cx);
        if file.editor.read(cx).value() == next.text {
            file.editor.update(cx, |editor, cx| {
                editor.set_selected_range(next.range, cx);
                editor.replace(next.new, window, cx);
            });
        }
        cx.notify();
    }

    pub fn next_card(&self, cx: &App) -> Option<AnyElement> {
        let next = self.next.as_ref()?;
        let file = self.open.get(self.active)?;
        if next.path != file.path {
            return None;
        }
        let p = palette(cx);
        let key = |key: &'static str| Keystroke::parse(key).ok().map(Kbd::new);
        Some(
            card(cx)
                .absolute()
                .right_4()
                .bottom_4()
                .w(px(420.))
                .max_w_full()
                .shadow_md()
                .p_2()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.soft)
                        .font_family(cx.theme().font_family.clone())
                        .child(
                            div()
                                .flex_1()
                                .child(format!("Next edit, line {}", next.line)),
                        )
                        .children(key("tab"))
                        .child(if self.at_next(cx) {
                            "accept"
                        } else {
                            "go there"
                        })
                        .children(key("escape"))
                        .child("dismiss"),
                )
                .child(
                    v_flex()
                        .id("next-diff")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .child(diff_lines(&next.diff, 40, cx)),
                )
                .into_any_element(),
        )
    }
}
