//! Code written from a description, shown as a diff in the text until someone decides about it.

use crate::editor::{EditorView, OpenFile};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::{Level, ModelInfo};
use debil_core::{assist, diff};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    EditorState, Input, InputEvent, InputState, LineDecoration, LineDecorationProvider,
    RopeExt as _, Spacer, SpacerProvider,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::*;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct Rewrite {
    /// The whole text with the new code in it.
    text: String,
    range: Range<usize>,
    old: String,
}

/// Which lines are new, and what stood in their place.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Marks {
    new: Vec<Range<usize>>,
    old: Vec<Gone>,
}

/// Lines that are gone, and the row they are shown at.
#[derive(Debug, PartialEq)]
struct Gone {
    row: usize,
    /// Above the row. Only after the last one there is no row below them.
    above: bool,
    lines: Vec<String>,
}

impl Marks {
    fn of(rewrite: &Rewrite) -> Self {
        let Rewrite { text, range, old } = rewrite;
        let start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let end = text[range.end..].find('\n');
        let end = end.map_or(text.len(), |at| range.end + at + 1);
        let before = [&text[start..range.start], old, &text[range.end..end]].concat();
        let first = text[..start].matches('\n').count();
        let last = text.matches('\n').count();
        let mut marks = Self::default();
        for (gone, new) in diff::changed_lines(&before, &text[start..end]) {
            let row = first + new.start;
            if !gone.is_empty() {
                let lines = before.lines().skip(gone.start).take(gone.len());
                marks.old.push(Gone {
                    row: row.min(last),
                    above: row <= last,
                    lines: lines.map(str::to_owned).collect(),
                });
            }
            if !new.is_empty() {
                marks.new.push(row..first + new.end);
            }
        }
        marks
    }
}

impl SpacerProvider for Marks {
    fn spacers(&self, _: Range<usize>, cx: &App) -> Vec<Spacer> {
        let color = palette(cx).removed;
        let spacer = |gone: &Gone| {
            let spacer = match gone.above {
                true => Spacer::above(gone.row, gone.lines.len()),
                false => Spacer::below(gone.row, gone.lines.len()),
            };
            spacer.with_background(color)
        };
        self.old.iter().map(spacer).collect()
    }
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let color = palette(cx).added;
        let new = self.new.iter().flat_map(Range::clone);
        new.filter(|row| rows.contains(row))
            .map(|row| LineDecoration::new(row).with_background(color))
            .collect()
    }
}

/// Text painted over the editor: a line that is gone, or a note after the end of a row.
struct Note {
    at: Point<Pixels>,
    text: SharedString,
    label: bool,
}

/// What is painted at rows of an editor: the lines that are gone, and one note.
fn notes(
    editor: &EditorState,
    marks: &Marks,
    note: Option<&(usize, SharedString)>,
    tab: usize,
) -> (Pixels, Vec<Note>) {
    let mut notes = Vec::new();
    // Text that is scrolled to the side must not cover the line numbers.
    let mut edge = px(0.);
    let Some(height) = editor.line_height() else {
        return (edge, notes);
    };
    let text = editor.text();
    let left = |row: usize| {
        let at = text.position_to_offset(&lsp_types::Position::new(row as u32, 0));
        editor.range_to_bounds(&(at..at)).map(|b| b.left())
    };
    for gone in &marks.old {
        let (Some(row), Some(left)) = (editor.row_bounds(gone.row), left(gone.row)) else {
            continue;
        };
        edge = left - editor.scroll_offset().x;
        let top = match gone.above {
            true => row.top() - height * gone.lines.len() as f32,
            false => row.bottom(),
        };
        notes.extend(gone.lines.iter().enumerate().map(|(n, line)| Note {
            at: point(left, top + height * n as f32),
            text: visible(line).replace('\t', &" ".repeat(tab)).into(),
            label: false,
        }));
    }
    if let Some((row, label)) = note {
        let next = lsp_types::Position::new(*row as u32 + 1, 0);
        let end = match *row < text.offset_to_position(text.len()).line as usize {
            true => text.position_to_offset(&next) - 1,
            false => text.len(),
        };
        if let Some(end) = editor.range_to_bounds(&(end..end)) {
            notes.push(Note {
                at: point(end.right() + px(12.), end.top()),
                text: label.clone(),
                label: true,
            });
        }
    }
    (edge, notes)
}

/// Paints the lines that are gone and `note`, a row and its text, where the editor has them.
pub(crate) fn overlay(
    file: &OpenFile,
    note: Option<(usize, SharedString)>,
) -> impl IntoElement + use<> {
    let (editor, marks) = (file.editor.clone(), file.marks.clone());
    let tab = file.indentation.tab_size;
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
        let state = editor.read(cx);
        let height = state.line_height().unwrap_or(px(20.));
        let (edge, notes) = notes(state, &marks, note.as_ref(), tab);
        let (p, theme) = (palette(cx), cx.theme());
        let (size, mono, ui) = (
            theme.mono_font_size,
            theme.mono_font_family.clone(),
            theme.font_family.clone(),
        );
        let left = bounds.left().max(edge);
        let mask = Bounds::from_corners(point(left, bounds.top()), bounds.bottom_right());
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            for note in notes {
                let (family, color) = match note.label {
                    true => (ui.clone(), p.blue),
                    false => (mono.clone(), p.soft),
                };
                let run = TextRun {
                    len: note.text.len(),
                    font: font(family),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let system = window.text_system().clone();
                let line = system.shape_line(note.text, size, &[run], None);
                if note.label {
                    let around = Bounds::new(
                        note.at - point(px(6.), px(0.)),
                        gpui_kit::size(line.width + px(12.), height),
                    );
                    window.paint_quad(fill(around, p.fill).corner_radii(px(4.)));
                }
                let _ = line.paint(note.at, height, TextAlign::Left, None, window, cx);
            }
        });
    };
    canvas(|_, _, _| (), paint)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

impl EditorView {
    /// Rewrites the selection as described. Undo brings the old text back.
    pub(crate) fn inline_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.open.get(self.active);
        let text = file.filter(|f| f.other.is_none() && !f.preview);
        if text.is_none() || self.rewriting.is_some() || !self.shows_file() {
            return;
        }
        self.may_send(window, cx, |this, window, cx| {
            this.describe(false, window, cx)
        });
    }

    /// The agent that writes, and the model it falls back to.
    pub(crate) fn writer(&self, cx: &App) -> (String, Option<String>) {
        let model = self.model.read(cx);
        let session = self.session_id(cx).and_then(|id| model.session(&id));
        match session {
            Some(session) => (session.meta.agent.clone(), session.meta.model.clone()),
            None => (model.draft.agent.clone(), model.draft.model.clone()),
        }
    }

    /// `again` changes the new code that waits for a decision once more.
    pub(crate) fn describe(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let editor = file.editor.read(cx);
        let waiting = file.rewrite.as_ref().filter(|_| again);
        let range = waiting.map_or(editor.selected_range(), |r| r.range.clone());
        let title = match range.is_empty() {
            true => "Write code here".to_owned(),
            false => {
                // The mark of the selection is not shown while something else has the keyboard.
                let text = editor.text();
                let first = text.offset_to_position(range.start).line + 1;
                let last = text
                    .offset_to_position(range.end.max(range.start + 1) - 1)
                    .line
                    + 1;
                match first == last {
                    true => format!("Change line {first}"),
                    false => format!("Change lines {first} to {last}"),
                }
            }
        };
        let title = SharedString::from(title);
        let agent = self.writer(cx).0;
        let root = self.root.clone();
        self.model.update(cx, |model, cx| {
            model.load_models(&agent, root.as_deref(), cx)
        });
        let known = self.model.read(cx).models_of(&agent, root.as_deref());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Describe what you want"));
        let (view, read) = (cx.weak_entity(), input.clone());
        let go = Rc::new(move |window: &mut Window, cx: &mut App| {
            let wish = read.read(cx).value().trim().to_owned();
            if wish.is_empty() {
                return false;
            }
            let _ = view.update(cx, |this, cx| {
                this.start_writing(again, range.clone(), &wish, window, cx)
            });
            true
        });
        // The key that accepts the code also sends the description.
        let send = go.clone();
        let keys = window.subscribe(&input, cx, move |_, event: &InputEvent, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) && send(window, cx)
            {
                window.close_dialog(cx);
            }
        });
        let first = std::cell::Cell::new(true);
        let model = self.model.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let _ = &keys;
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (on_ok, on_click) = (go.clone(), go.clone());
            dialog
                .title(title.clone())
                .w(px(480.))
                .child(Input::new(&input).aria_label(title.clone()))
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(model_button(&model, &agent, &known, cx))
                        .child(div().flex_1())
                        .child(
                            Button::new("cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").primary().label("Go").on_click(
                            move |_, window, cx| {
                                if on_click(window, cx) {
                                    window.close_dialog(cx);
                                }
                            },
                        )),
                )
        });
    }

    pub(crate) fn start_writing(
        &mut self,
        again: bool,
        range: Range<usize>,
        wish: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(file), Some(root)) = (self.open.get(self.active), self.root.clone()) else {
            return;
        };
        let (place, name) = (file.path.clone(), self.short(&file.path));
        let text = file.editor.read(cx).value().to_string();
        let Some(old) = text.get(range.clone()).map(str::to_owned) else {
            return;
        };
        // What was there before the first rewrite, not what this one replaces.
        let first = file.rewrite.as_ref().filter(|_| again);
        let first = first.map(|r| r.old.clone());
        let prompt = assist::rewrite(&name, &text[..range.start], &old, &text[range.end..], wish);
        let (agent, own) = self.writer(cx);
        let answer = self.model.update(cx, |model, cx| {
            let chosen = model.settings.inline_models.get(&agent).cloned();
            model.assist_with(&root, agent, own, chosen, prompt, cx)
        });
        self.drop_next(cx);
        self.rewriting = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rewriting = None;
                cx.notify();
                let new = match answer {
                    Ok(answer) => assist::in_place_of(&name, &old, &answer),
                    Err(error) => {
                        return this.say(
                            Level::Warning,
                            format!("Nothing was changed: {error}"),
                            cx,
                        );
                    }
                };
                this.put_code(&place, (text, range), new, first, window, cx);
            });
        }));
        cx.notify();
    }

    /// Puts new code in place of a range of the text as it was when it was asked for. `first` is
    /// what Reject brings back if that is not what stands there.
    pub(crate) fn put_code(
        &mut self,
        path: &Path,
        (text, range): (String, Range<usize>),
        new: String,
        first: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return;
        };
        let file = &mut self.open[index];
        let old = text[range.clone()].to_owned();
        let now = file.editor.read(cx).value().to_string();
        // Someone may have typed on elsewhere.
        let here = diff::moved(&range, &text, &now);
        let Some(here) = here.filter(|r| now.get(r.clone()) == Some(&*old)) else {
            let text = "The code changed meanwhile, so nothing was replaced.";
            return self.say(Level::Warning, text, cx);
        };
        let range = here.start..here.start + new.len();
        file.editor.update(cx, |editor, cx| {
            editor.set_selected_range(here, cx);
            editor.replace(new, window, cx);
        });
        file.rewrite = Some(Rewrite {
            text: file.editor.read(cx).value().to_string(),
            range,
            old: first.unwrap_or(old),
        });
        self.show_rewrite(index, cx);
    }

    /// The text was edited while new code waits for a decision.
    pub(crate) fn follow_rewrite(&mut self, index: usize, cx: &mut Context<Self>) {
        let file = &mut self.open[index];
        let Some(rewrite) = &mut file.rewrite else {
            return;
        };
        let now = file.editor.read(cx).value().to_string();
        if now != rewrite.text {
            let range = diff::moved(&rewrite.range, &rewrite.text, &now);
            // Undone by hand, there is nothing left to decide.
            let range = range.filter(|r| now.get(r.clone()) != Some(&*rewrite.old));
            match range {
                Some(range) => (rewrite.range, rewrite.text) = (range, now),
                None => file.rewrite = None,
            }
        }
        self.show_rewrite(index, cx);
    }

    /// Shows what the new code replaced, or nothing any more.
    pub(crate) fn show_rewrite(&mut self, index: usize, cx: &mut Context<Self>) {
        let file = &mut self.open[index];
        let marks = file.rewrite.as_ref().map(Marks::of).unwrap_or_default();
        if marks == *file.marks {
            return;
        }
        file.marks = Rc::new(marks);
        file.band.set_provider(file.marks.clone(), cx);
        let marks = file.marks.clone();
        file.editor
            .update(cx, |editor, cx| editor.set_spacer_provider(Some(marks), cx));
        cx.notify();
    }

    pub(crate) fn decides(&self) -> bool {
        let file = self.open.get(self.active);
        file.is_some_and(|f| f.rewrite.is_some() && !f.preview) && self.shows_file()
    }

    /// Keeps the new code, or puts the old one back.
    pub(crate) fn decide(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.active;
        let Some(done) = self.open.get_mut(index).and_then(|f| f.rewrite.take()) else {
            return;
        };
        if !keep {
            self.open[index].editor.update(cx, |editor, cx| {
                editor.set_selected_range(done.range, cx);
                editor.replace(done.old, window, cx);
            });
        }
        self.show_rewrite(index, cx);
        self.focus_file(window, cx);
        cx.notify();
    }

    /// The question whether new code may stay, or that it is being written.
    pub(crate) fn rewrite_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let waits = self.decides();
        if !waits && self.rewriting.is_none() {
            return None;
        }
        let p = palette(cx);
        let os = cx.platform_info().os;
        let key = |key| Keystroke::parse_with_os(key, os).ok().map(Kbd::new);
        let row = h_flex()
            .gap_1()
            .text_size(crate::theme::scaled(13.))
            .text_color(p.soft)
            .font_family(cx.theme().font_family.clone());
        let row = if self.rewriting.is_some() {
            row.child(working_mark(px(14.), p.text))
                .child(div().flex_1().px_1().child("Writing code"))
                .child(
                    quiet("rewrite-cancel", cx)
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rewriting = None;
                            cx.notify();
                        })),
                )
        } else {
            row.child(
                quiet("rewrite-again", cx)
                    .small()
                    .label("Change more…")
                    .on_click(cx.listener(|this, _, window, cx| this.describe(true, window, cx))),
            )
            .child(
                quiet("rewrite-reject", cx)
                    .small()
                    .label("Reject")
                    .on_click(cx.listener(|this, _, window, cx| this.decide(false, window, cx))),
            )
            .children(key("secondary-shift-backspace"))
            .child(
                solid("rewrite-accept", cx)
                    .small()
                    .label("Accept")
                    .on_click(cx.listener(|this, _, window, cx| this.decide(true, window, cx))),
            )
            .children(key("secondary-enter"))
        };
        let card = card(cx)
            .absolute()
            .right_4()
            .bottom_4()
            .w_auto()
            .shadow_md()
            .p_2()
            .child(row);
        Some(card.into_any_element())
    }
}

/// Which model of an agent writes code on Ctrl+I.
fn model_button(
    model: &Entity<crate::model::Model>,
    agent: &str,
    known: &[ModelInfo],
    cx: &App,
) -> impl IntoElement + use<> {
    let known = known.to_vec();
    let chosen = model.read(cx).settings.inline_models.get(agent).cloned();
    let label = match &chosen {
        Some(id) => model_label(&known, Some(id)),
        None => "Fast model".into(),
    };
    let (model, agent) = (model.clone(), agent.to_owned());
    Button::new("inline-model")
        .small()
        .outline()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            let fast = (None, "Fast model of the agent".to_owned());
            let all = known.iter().map(|m| (Some(m.id.clone()), visible(&m.name)));
            for (id, name) in std::iter::once(fast).chain(all) {
                let (model, agent) = (model.clone(), agent.clone());
                menu = menu.item(PopupMenuItem::new(name).checked(id == chosen).on_click(
                    move |_, _, cx| {
                        model.update(cx, |model, cx| {
                            let models = &mut model.settings.inline_models;
                            match &id {
                                Some(id) => models.insert(agent.clone(), id.clone()),
                                None => models.remove(&agent),
                            };
                            model.save_settings(cx);
                        });
                    },
                ));
            }
            menu.scrollable(true).max_h(px(320.))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(text: &str, new: &str, old: &str) -> Marks {
        let start = text.find(new).unwrap();
        Marks::of(&Rewrite {
            text: text.into(),
            range: start..start + new.len(),
            old: old.into(),
        })
    }

    #[::core::prelude::v1::test]
    fn old_lines_stand_above_the_new_ones() {
        let gone = |row, above, lines: &[&str]| Gone {
            row,
            above,
            lines: lines.iter().map(|l| l.to_string()).collect(),
        };
        // A piece of a line counts as the whole line.
        let part = marks("a\nlet x = 2;\nb\n", "2", "1");
        assert_eq!(part.new, [1..2; 1]);
        assert_eq!(part.old, [gone(1, true, &["let x = 1;"])]);
        let more = marks("a\nx\ny\nb\n", "x\ny\n", "x\n");
        assert_eq!((more.new, more.old), (vec![2..3; 1], vec![]));
        let less = marks("a\nb", "b", "b\nc");
        assert_eq!(less.old.len(), 1);
        let end = marks("a\n", "a\n", "a\nb\n");
        assert_eq!(end.old, [gone(1, true, &["b"])]);
    }
}
