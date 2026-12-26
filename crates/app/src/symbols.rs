//! What a model can do with a function, a selection or what was copied: explain it, change it,
//! describe it in a comment, or fit it into the file.

use crate::editor::EditorView;
use crate::model::Fetch;
use crate::question::Question;
use crate::shell::agree;
use crate::theme::palette;
use crate::ui::*;
use debil_core::assist;
use debil_core::event::Level;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{CodeActionProvider, EditorState, InputHitArea, RopeExt as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::*;
use lsp_types::{CodeAction, Diagnostic, Position};
use serde_json::{Value, json};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the menu waits for the language server to name the function around the cursor.
const PATIENCE: Duration = Duration::from_millis(600);

/// An answer about a piece of code, beside it.
pub(crate) struct Explained {
    path: PathBuf,
    name: String,
    /// `src/a.rs:12`
    place: String,
    state: Fetch<String>,
    /// Dropping it stops the agent.
    _task: Task<()>,
}

/// The smallest function, type or the like around a position, from the answer of a server.
pub(crate) fn around(symbols: &Value, at: Position) -> Option<(String, lsp_types::Range)> {
    let mut found: Option<(String, lsp_types::Range)> = None;
    let mut left: Vec<&Value> = symbols.as_array()?.iter().collect();
    while let Some(symbol) = left.pop() {
        left.extend(symbol["children"].as_array().into_iter().flatten());
        // Class, method, constructor, enum, interface, function and struct.
        let kind = symbol["kind"].as_u64();
        if !matches!(kind, Some(5 | 6 | 9 | 10 | 11 | 12 | 23)) {
            continue;
        }
        let range = symbol.get("range").unwrap_or(&symbol["location"]["range"]);
        let Ok(range) = serde_json::from_value::<lsp_types::Range>(range.clone()) else {
            continue;
        };
        let inside = range.start <= at && at <= range.end;
        // Of two around it, the one that begins later is within the other.
        if inside && found.as_ref().is_none_or(|(_, r)| r.start <= range.start) {
            let name = symbol["name"].as_str().unwrap_or_default();
            found = Some((name.to_owned(), range));
        }
    }
    found
}

/// `12` or `12:5`, as people count.
fn line_of(text: &str) -> Option<Position> {
    let (line, column) = text.split_once([':', ',']).unwrap_or((text, "1"));
    let number = |text: &str| Some(text.trim().parse::<u32>().ok()?.max(1) - 1);
    Some(Position::new(number(line)?, number(column)?))
}

/// All names in a file with their depth and place, in the order of the text.
fn outline(symbols: &Value) -> Vec<(String, u64, Position)> {
    fn add(list: &Value, depth: usize, all: &mut Vec<(String, u64, Position)>) {
        for symbol in list.as_array().into_iter().flatten() {
            let own = &symbol["selectionRange"];
            let range = [own, &symbol["location"]["range"]]
                .into_iter()
                .find(|range| !range.is_null());
            let start = range.map(|range| range["start"].clone());
            let start = start.and_then(|start| serde_json::from_value(start).ok());
            if let (Some(name), Some(start)) = (symbol["name"].as_str(), start) {
                let name = format!("{}{}", "    ".repeat(depth), visible(name));
                all.push((name, symbol["kind"].as_u64().unwrap_or_default(), start));
            }
            add(&symbol["children"], depth + 1, all);
        }
    }
    let mut all = Vec::new();
    add(symbols, 0, &mut all);
    all.sort_by_key(|(_, _, start)| *start);
    all
}

/// Entries of the menu behind Ctrl+. that a model does.
pub(crate) struct Ours {
    pub view: WeakEntity<EditorView>,
    pub path: PathBuf,
}

impl CodeActionProvider for Ours {
    fn id(&self) -> SharedString {
        "model".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let at = text.offset_to_position(range.start);
        let asked = self.view.update(cx, |view, cx| {
            let problems = view.problems_at(&self.path, at, text.offset_to_position(range.end), cx);
            let symbols = range.is_empty().then(|| view.ask_symbols(&self.path, cx));
            (problems, symbols.flatten())
        });
        let Ok((problems, symbols)) = asked else {
            return Task::ready(Ok(vec![]));
        };
        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let symbols = match symbols {
                Some(answer) => match answer.with_timeout(PATIENCE, &executor).await {
                    Ok(answer) => answer.unwrap_or_default(),
                    Err(_) => Value::Null,
                },
                None => Value::Null,
            };
            let action = |title: String, what: &str, range: &Range<usize>| CodeAction {
                title,
                data: Some(json!({ "what": what, "start": range.start, "end": range.end })),
                ..CodeAction::default()
            };
            let mut actions = Vec::new();
            if !problems.is_empty() {
                actions.push(action(
                    "Explain and fix with the agent".into(),
                    "fix",
                    &range,
                ));
            }
            let symbol = around(&symbols, at).map(|(name, r)| {
                let whole = text.position_to_offset(&r.start)..text.position_to_offset(&r.end);
                (format!("“{}”", visible(&name)), whole)
            });
            let piece = match range.is_empty() {
                false => Some(("the selection".to_owned(), range)),
                true => symbol,
            };
            if let Some((name, range)) = piece {
                actions.push(action(format!("Explain {name}"), "explain", &range));
                actions.push(action(format!("Refactor {name}…"), "refactor", &range));
                actions.push(action(
                    format!("Describe {name} in a comment"),
                    "comment",
                    &range,
                ));
            }
            Ok(actions)
        })
    }

    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        let (view, data) = (self.view.clone(), action.data.unwrap_or_default());
        let at = |key: &str| data[key].as_u64().unwrap_or(0) as usize;
        let (range, what) = (at("start")..at("end"), data["what"].clone());
        // The editor that asks is still being updated.
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| {
                view.do_with(what.as_str().unwrap_or_default(), range, window, cx)
            });
        });
        Task::ready(Ok(()))
    }
}

impl EditorView {
    /// Lets the agent do something with a piece of the open file.
    pub(crate) fn do_with(
        &mut self,
        what: &str,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match what {
            "fix" => self.fix_with_agent(range, window, cx),
            "explain" => self.explain(range, window, cx),
            "refactor" => self.may_send(window, cx, move |view, window, cx| {
                view.select(range.clone(), cx);
                view.describe(false, window, cx);
            }),
            "comment" => self.may_send(window, cx, move |view, window, cx| {
                let wish = "Put a documentation comment on it, in the form this language uses, that \
                            says what it does and what is not obvious. If it has one, make it fit the \
                            code. Leave the code itself exactly as it is.";
                view.start_writing(false, range.clone(), wish, window, cx);
            }),
            _ => {}
        }
    }

    /// Goes to a function, a type or the like of the open file.
    pub(crate) fn go_to_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.open.get(self.active).filter(|f| f.other.is_none());
        let Some(path) = file.map(|f| f.path.clone()) else {
            return self.say(Level::Info, "Open a file first.", cx);
        };
        let Some(answer) = self.ask_symbols(&path, cx) else {
            let text =
                "The names in this file are not known. That takes a language server that runs.";
            return self.say(Level::Info, text, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let list = match answer {
                    Ok(symbols) => outline(&symbols),
                    Err(error) => return this.say(Level::Warning, error, cx),
                };
                if list.is_empty() {
                    return this.say(
                        Level::Info,
                        "This file has no functions, types or the like.",
                        cx,
                    );
                }
                let icon = |kind| match kind {
                    // Methods, constructors and functions, then types, then fields and values.
                    6 | 9 | 12 => IconName::SquareFunction,
                    2 | 3 | 4 | 5 | 10 | 11 | 23 | 26 => IconName::Box,
                    _ => IconName::Variable,
                };
                let shown = list
                    .iter()
                    .map(|(name, kind, _)| (name.clone(), icon(*kind)));
                let (shown, view) = (shown.collect(), cx.weak_entity());
                let title = "Go to a symbol in the file";
                crate::palette::choose(title, shown, window, cx, move |at, window, cx| {
                    let Some((_, _, place)) = list.get(at) else {
                        return;
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.open_place(path.clone(), Some(*place), window, cx)
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.open.get(self.active).filter(|f| f.other.is_none());
        let Some(path) = file.map(|f| f.path.clone()) else {
            return self.say(Level::Info, "Open a file first.", cx);
        };
        let view = cx.weak_entity();
        Question::new("Go to a line", "12, or 12:5 with the column", "Go")
            .check(|text| match line_of(text) {
                Some(_) => None,
                None => Some("Write a number, such as 12, or 12:5 with the column.".into()),
            })
            .ask(window, cx, move |text, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.open_place(path.clone(), line_of(&text), window, cx)
                });
            });
    }

    fn select(&self, range: Range<usize>, cx: &mut Context<Self>) {
        if let Some(file) = self.open.get(self.active) {
            file.editor
                .update(cx, |editor, cx| editor.set_selected_range(range, cx));
        }
    }

    /// Does something that sends the open file to a model, once the person agrees if it is kept
    /// from models.
    pub(crate) fn may_send(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) {
        let file = self.open.get(self.active);
        if !file.is_some_and(|f| f.private.get()) {
            return then(self, window, cx);
        }
        let view = cx.weak_entity();
        agree(
            "Send this file to a model?",
            "It is kept from models: Git ignores it, .debilignore names it, or it is outside the project.",
            "Send",
            window,
            cx,
            move |window, cx| {
                let (view, then) = (view.clone(), then.clone());
                // The next dialog opens once this one is gone.
                window.defer(cx, move |window, cx| {
                    let _ = view.update(cx, |this, cx| then(this, window, cx));
                });
            },
        );
    }

    /// Fits what was copied into the language and the style of the file.
    pub(crate) fn smart_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.open.get(self.active);
        let text = file.filter(|f| f.other.is_none() && !f.preview);
        if text.is_none() || !self.shows_file() || self.rewriting.is_some() {
            return;
        }
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(copied) = copied.filter(|text| !text.trim().is_empty()) else {
            return self.say(
                Level::Info,
                "Nothing was copied that can be pasted here.",
                cx,
            );
        };
        self.may_send(window, cx, move |this, window, cx| {
            let Some(file) = this.open.get(this.active) else {
                return;
            };
            let range = file.editor.read(cx).selected_range();
            let wish = assist::fit(&copied);
            this.start_writing(false, range, &wish, window, cx);
        });
    }

    /// Hands the problems at a place over to the agent of the session.
    fn fix_with_agent(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let text = file.editor.read(cx).text().clone();
        let (from, to) = (range.start, range.end);
        let [from, to] = [from, to].map(|at| text.offset_to_position(at.min(text.len())));
        let name = self.short(&file.path);
        let problems = self.problems_at(&file.path, from, to, cx);
        let lines = problems.iter().map(|problem| {
            let line = problem.range.start.line + 1;
            format!("- `{name}:{line}` {}", problem.message.trim())
        });
        let lines: Vec<String> = lines.collect();
        let text = format!(
            "Explain where this comes from, and fix it:\n{}\n",
            lines.join("\n")
        );
        self.send_to_chat(text, window, cx);
    }

    /// Ctrl+Shift+Click. Whether there was something to explain.
    pub(crate) fn explain_at(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(file) = self.open.get(self.active) else {
            return false;
        };
        let editor = file.editor.read(cx);
        let Some(InputHitArea::Text { offset, .. }) = editor.hit_test(position).map(|hit| hit.area)
        else {
            return false;
        };
        let text = editor.value();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let before = text[..offset].rsplit(|c| !is_word(c)).next().unwrap_or("");
        let after = text[offset..].split(|c| !is_word(c)).next().unwrap_or("");
        let word = offset - before.len()..offset + after.len();
        if word.is_empty() {
            return false;
        }
        self.explain(word, window, cx);
        true
    }

    fn explain(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.may_send(window, cx, move |this, _, cx| {
            this.ask_about(range.clone(), cx);
        });
    }

    fn ask_about(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let (Some(file), Some(root)) = (self.open.get(self.active), self.root.clone()) else {
            return;
        };
        let text = file.editor.read(cx).value();
        let Some(piece) = text.get(range.clone()) else {
            return;
        };
        let line = text[..range.start].matches('\n').count() + 1;
        let place = format!("{}:{line}", self.short(&file.path));
        let prompt = assist::explain(&place, piece, &text, range.start);
        let first = piece.trim().lines().next().unwrap_or_default();
        let name = crate::session_view::cut_middle(first, 60);
        let agent = self.writer(cx).0;
        let answer = self.model.update(cx, |model, cx| {
            model.assist(&root, Some(&agent), prompt, cx)
        });
        let path = file.path.clone();
        let task = cx.spawn(async move |this, cx| {
            let state = match answer.await {
                Ok(text) => Fetch::Done(text),
                Err(error) => Fetch::Failed(error),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(explained) = &mut this.explained {
                    explained.state = state;
                    cx.notify();
                }
            });
        });
        self.explained = Some(Explained {
            path,
            name,
            place,
            state: Fetch::Loading,
            _task: task,
        });
        cx.notify();
    }

    pub(crate) fn explained_card(&self, path: &Path, cx: &mut Context<Self>) -> Option<AnyElement> {
        let about = self.explained.as_ref().filter(|e| e.path == path)?;
        let p = palette(cx);
        let body = match &about.state {
            Fetch::Done(text) => markdown("explained", text.clone()).into_any_element(),
            Fetch::Failed(error) => div()
                .text_color(p.soft)
                .child(format!("There is no explanation: {}", visible(error)))
                .into_any_element(),
            _ => h_flex()
                .gap_2()
                .text_color(p.soft)
                .child(working_mark(px(14.), p.text))
                .child("Reading the code")
                .into_any_element(),
        };
        let done = match &about.state {
            Fetch::Done(text) => {
                let (name, place) = (&about.name, &about.place);
                Some(format!("About `{name}` in `{place}`:\n{}\n", text.trim()))
            }
            _ => None,
        };
        let head = h_flex()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_medium()
                    .child(visible(&about.name)),
            )
            .children(done.map(|text| {
                quiet("explained-to-chat", cx)
                    .xsmall()
                    .icon(IconName::MessageSquarePlus)
                    .tooltip("Add to the message")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send_to_chat(text.clone(), window, cx)
                    }))
            }))
            .child(
                quiet("close-explained", cx)
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.explained = None;
                        cx.notify();
                    })),
            );
        let card = card(cx)
            .absolute()
            .top_2()
            .right_4()
            .w(px(440.))
            .max_w_full()
            .shadow_md()
            .p_3()
            .gap_2()
            .font_family(cx.theme().font_family.clone())
            .text_size(crate::theme::scaled(13.))
            // The text below must not take the click.
            .occlude()
            .child(head)
            .child(
                div()
                    .id("explained-text")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .child(body),
            );
        Some(card.into_any_element())
    }

    fn problems_at(&self, path: &Path, from: Position, to: Position, cx: &App) -> Vec<Diagnostic> {
        let all = self.model.read(cx).languages.problems(path).iter();
        all.filter(|d| d.range.start <= to && d.range.end >= from)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_outline_follows_the_text() {
        let at = |line: u32| json!({ "start": { "line": line, "character": 0 }, "end": { "line": line, "character": 3 } });
        let symbols = json!([
            { "name": "late", "kind": 12, "selectionRange": at(9) },
            { "name": "Store", "kind": 23, "selectionRange": at(1),
              "children": [{ "name": "put", "kind": 6, "selectionRange": at(2) }] },
            { "name": "flat", "kind": 13, "location": { "range": at(5) } },
        ]);
        let names: Vec<_> = outline(&symbols)
            .into_iter()
            .map(|(name, ..)| name)
            .collect();
        assert_eq!(names, ["Store", "    put", "flat", "late"]);
        assert!(outline(&Value::Null).is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_line_is_typed_as_people_count() {
        assert_eq!(line_of("12"), Some(Position::new(11, 0)));
        assert_eq!(line_of(" 3:5 "), Some(Position::new(2, 4)));
        assert_eq!(line_of("0"), Some(Position::new(0, 0)));
        assert_eq!(line_of("a"), None);
        assert_eq!(line_of("3:"), None);
    }

    #[::core::prelude::v1::test]
    fn the_function_around_the_cursor() {
        let range = |a: u32, b: u32| json!({ "start": { "line": a, "character": 0 }, "end": { "line": b, "character": 1 } });
        let symbols = json!([
            { "name": "Shop", "kind": 23, "range": range(0, 20), "children": [
                { "name": "sell", "kind": 6, "range": range(2, 8) },
                { "name": "price", "kind": 8, "range": range(9, 9) },
            ]},
            { "name": "old", "kind": 12, "location": { "range": range(30, 40) } },
        ]);
        let at = |line| around(&symbols, Position::new(line, 0)).map(|(name, _)| name);
        assert_eq!(at(5).as_deref(), Some("sell"));
        assert_eq!(at(9).as_deref(), Some("Shop"));
        assert_eq!(at(35).as_deref(), Some("old"));
        assert_eq!(at(25), None);
    }
}
