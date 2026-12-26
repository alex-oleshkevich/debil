//! Code written from a description, shown as a diff in the text until someone decides about it.

use crate::editor::{EditorView, OpenFile};
use crate::theme::palette;
use crate::ui::*;
use debil_core::event::{Level, ModelInfo};
use crate::edit::Edit;
use debil_core::diff::{Part, Place};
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

/// So many lines that are gone are shown. A whole file is better looked at in the changes.
const MOST_GONE: usize = 300;

/// Moves the places the agent changed when somebody types.
pub(crate) fn follow(places: &mut Vec<Place>, edit: &Edit) {
    places.retain_mut(|place| {
        let Some(start) = edit.line(place.rows.start as u32 + 1) else {
            return false;
        };
        let start = start as usize - 1;
        let end = match place.rows.is_empty() {
            true => start,
            false => edit.line(place.rows.end as u32).map_or(start, |line| line as usize),
        };
        place.rows = start..end.max(start);
        true
    });
}

/// Which lines are new, and what stood in their place.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Marks {
    new: Vec<Range<usize>>,
    old: Vec<Gone>,
    /// Rows with buttons above them.
    lenses: Vec<usize>,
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
    /// What the agent changed. `last` is the last row of the text.
    pub fn changed<'a>(places: impl Iterator<Item = &'a Place>, last: usize) -> Self {
        let mut marks = Self::default();
        for Place { rows, gone, .. } in places {
            if !gone.is_empty() {
                let mut lines: Vec<String> = gone.iter().take(MOST_GONE).cloned().collect();
                if gone.len() > MOST_GONE {
                    lines.push(format!("… {} more lines", gone.len() - MOST_GONE));
                }
                marks.old.push(Gone {
                    row: rows.start.min(last),
                    above: rows.start <= last,
                    lines,
                });
            }
            if !rows.is_empty() {
                marks.new.push(rows.clone());
            }
        }
        marks
    }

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
        // Of two above one row the first is the upper one.
        let lenses = self.lenses.iter().map(|row| Spacer::above(*row, 1));
        self.old.iter().map(spacer).chain(lenses).collect()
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
            true => {
                let lens = marks.lenses.contains(&gone.row) as usize;
                row.top() - height * (gone.lines.len() + lens) as f32
            }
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

/// Buttons at the end of each place the agent changed, where the editor has it.
pub(crate) fn part_buttons(file: &OpenFile, view: WeakEntity<EditorView>) -> impl IntoElement + use<> {
    let editor = file.editor.clone();
    let lenses: Vec<usize> = file.lenses.iter().map(|lens| lens.row).collect();
    let places: Vec<(usize, usize, Part)> = file
        .changed
        .iter()
        .filter_map(|place| Some((place.rows.start, place.gone.len(), place.part.clone()?)))
        .collect();
    let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let state = editor.read(cx);
        let height = state.line_height().unwrap_or(px(20.));
        let last = state.text().offset_to_position(state.text().len()).line as usize;
        let mut tops = Vec::new();
        for (index, (row, gone, _)) in places.iter().enumerate() {
            let Some(at) = state.row_bounds((*row).min(last)) else {
                continue;
            };
            let gone = (*gone).min(MOST_GONE + 1) + lenses.contains(row) as usize;
            let gone = height * gone as f32;
            let top = if *row <= last { at.top() - gone } else { at.bottom() };
            // One whose beginning is scrolled away keeps its buttons as long as it is seen.
            let end = if *row <= last { at.top() } else { top + gone };
            let top = if top < bounds.top() && end > bounds.top() { bounds.top() } else { top };
            if top >= bounds.top() && top + height <= bounds.bottom() {
                tops.push((index, top));
            }
        }
        let mut shown = Vec::new();
        for (index, top) in tops {
            let part = &places[index].2;
            let mut buttons = decide_buttons(index, part, height, &view, cx);
            let size = buttons.layout_as_root(AvailableSpace::min_size(), window, cx);
            let at = point(bounds.right() - size.width - px(20.), top);
            buttons.prepaint_at(at, window, cx);
            shown.push(buttons);
        }
        shown
    };
    canvas(prepaint, |_, shown: Vec<AnyElement>, window, cx| {
        for mut buttons in shown {
            buttons.paint(window, cx);
        }
    })
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn decide_buttons(
    index: usize,
    part: &Part,
    height: Pixels,
    view: &WeakEntity<EditorView>,
    cx: &App,
) -> AnyElement {
    let p = palette(cx);
    let button = |id: &'static str, label: &'static str, action: &dyn Action, keep: bool| {
        let (view, part) = (view.clone(), part.clone());
        quiet((id, index), cx)
            .xsmall()
            .h(height - px(2.))
            .label(label)
            .tooltip_with_action(label, action, None)
            .on_click(move |_, window, cx| {
                let part = part.clone();
                let _ = view.update(cx, |this, cx| this.decide_part(part, keep, window, cx));
            })
    };
    h_flex()
        .h(height)
        .items_center()
        .rounded(px(5.))
        .border_1()
        .border_color(p.line)
        .bg(p.card)
        .font_family(cx.theme().font_family.clone())
        .occlude()
        .child(button("take-part", "Accept", &crate::AcceptPart, true))
        .child(button("reject-part", "Reject", &crate::RejectPart, false))
        .into_any_element()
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
    /// Whether the parts of the open file can be decided about now.
    pub(crate) fn can_decide_parts(&self, cx: &App) -> bool {
        let file = self.open.get(self.active);
        let file = file.filter(|f| !f.dirty && f.rewrite.is_none() && !f.changed.is_empty());
        let review = self.review.as_ref().map(|(review, _)| review.read(cx));
        file.zip(review).is_some_and(|(file, review)| review.can_decide(&file.path, cx))
    }

    pub(crate) fn decide_part(
        &mut self,
        part: Part,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        if let Some((review, _)) = &self.review {
            let path = file.path.clone();
            review.update(cx, |review, cx| review.decide(&path, part, keep, cx));
        }
        self.focus_file(window, cx);
    }

    /// The place the cursor is in. A change that only took lines away has the line after them.
    fn part_here(&self, cx: &App) -> Option<usize> {
        let file = self.open.get(self.active)?;
        let row = file.editor.read(cx).cursor_position().line as usize;
        file.changed.iter().position(|place| {
            (place.rows.start..place.rows.end.max(place.rows.start + 1)).contains(&row)
        })
    }

    pub(crate) fn decide_here(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_decide_parts(cx) {
            let dirty = self.open.get(self.active).is_some_and(|f| f.dirty && !f.changed.is_empty());
            if dirty {
                self.say(Level::Info, "Save the file first", cx);
            }
            return;
        }
        let part = self.part_here(cx).and_then(|at| {
            let place = &self.open[self.active].changed[at];
            Some((place.rows.start, place.part.clone()?))
        });
        if let Some((row, part)) = part {
            // The next press is about what comes after it.
            self.go_to(Some(lsp_types::Position::new(row as u32, 0)), window, cx);
            self.decide_part(part, keep, window, cx);
        } else {
            // Nobody decides about what they have not seen.
            self.step_part(false, window, cx);
        }
    }

    pub(crate) fn step_part(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let row = file.editor.read(cx).cursor_position().line as usize;
        let mut rows = file.changed.iter().map(|place| place.rows.start);
        let next = match back {
            true => rows.rfind(|start| *start < row),
            false => rows.find(|start| *start > row),
        };
        match next {
            Some(row) => {
                self.go_to(Some(lsp_types::Position::new(row as u32, 0)), window, cx)
            }
            // On to the next file.
            None => self.step_change(back, window, cx),
        }
    }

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
        self.show_marks(index, cx);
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
        self.show_marks(index, cx);
    }

    /// Shows what the new code replaced, or what the agent changed.
    pub(crate) fn show_marks(&mut self, index: usize, cx: &mut Context<Self>) {
        let file = &mut self.open[index];
        let marks = match &file.rewrite {
            Some(rewrite) => Marks::of(rewrite),
            // New code that waits for a decision comes first.
            None if file.changed.is_empty() => Marks::default(),
            None => {
                let text = file.editor.read(cx).text();
                let last = text.offset_to_position(text.len()).line as usize;
                // An undone change is none, though the diff is only read again when it is saved.
                let same = |place: &&Place| {
                    let lines = place.rows.clone().filter(|row| *row <= last);
                    lines.map(|row| text.slice_line(row).to_string()).eq(place.gone.iter().cloned())
                };
                Marks::changed(file.changed.iter().filter(|place| !same(place)), last)
            }
        };
        let text = file.editor.read(cx).text();
        let last = text.offset_to_position(text.len()).line as usize;
        let rows = file.lenses.iter().map(|lens| lens.row);
        let marks = Marks {
            lenses: rows.filter(|row| *row <= last).collect(),
            ..marks
        };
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
        self.show_marks(index, cx);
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
            .children(key(crate::cmd!("shift-backspace")))
            .child(
                solid("rewrite-accept", cx)
                    .small()
                    .label("Accept")
                    .on_click(cx.listener(|this, _, window, cx| this.decide(true, window, cx))),
            )
            .children(key(crate::cmd!("enter")))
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
