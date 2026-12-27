//! Buttons above functions and types: what the agent can do with one, and to debug a test.

use crate::editor::{EditorView, OpenFile};
use crate::symbols::around;
use crate::theme::{palette, scaled};
use debil_core::event::Level;
use gpui_kit::component::input::RopeExt as _;
use debil_core::testing::Outcome;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::Position;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// A file with more of them is no place for buttons.
const MOST: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lens {
    /// The row the buttons are above, with the comment and what else belongs to the function.
    pub row: usize,
    /// Where its name is.
    pub at: Position,
    /// What to run to debug it, for a test.
    pub test: Option<String>,
    pub can_debug: bool,
    /// Only a test, which the language server does not know as a function.
    pub bare: bool,
}

/// The functions and types of a file, without those inside of functions.
fn lenses(symbols: &Value) -> Vec<Lens> {
    let mut all = Vec::new();
    let mut left: Vec<&Value> = symbols.as_array().into_iter().flatten().collect();
    while let Some(symbol) = left.pop() {
        let kind = symbol["kind"].as_u64().unwrap_or_default();
        let whole = symbol.get("range").unwrap_or(&symbol["location"]["range"]);
        let name = symbol.get("selectionRange").unwrap_or(whole);
        let start = |range: &Value| serde_json::from_value::<Position>(range["start"].clone()).ok();
        // Class, method, constructor, enum, interface, function and struct.
        if matches!(kind, 5 | 6 | 9 | 10 | 11 | 12 | 23)
            && let (Some(first), Some(at)) = (start(whole), start(name))
        {
            all.push(Lens {
                row: first.line as usize,
                at,
                test: None,
                can_debug: false,
                bare: false,
            });
        }
        if !matches!(kind, 6 | 9 | 12) {
            left.extend(symbol["children"].as_array().into_iter().flatten());
        }
    }
    all.sort_by_key(|lens| lens.row);
    all.dedup_by_key(|lens| lens.row);
    all
}

impl EditorView {
    /// Finds the functions of a file, once its server has read what was typed.
    pub(crate) fn read_lenses(&mut self, path: &Path, wait: Duration, cx: &mut Context<Self>) {
        let on = self.model.read(cx).settings.lenses;
        let root = self.root.clone();
        let Some(index) = self.open.iter().position(|f| f.path == path) else {
            return;
        };
        if !on {
            if !std::mem::take(&mut self.open[index].lenses).is_empty() {
                self.show_marks(index, cx);
            }
            return;
        }
        let path = path.to_owned();
        self.open[index]._lenses = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let asked = this.update(cx, |this, cx| this.ask_symbols(&path, cx));
            // Tests of some languages are found without a server.
            let symbols = match asked {
                Ok(Some(answer)) => answer.await.ok(),
                Ok(None) => Some(Value::Null),
                Err(_) => None,
            };
            let Some(symbols) = symbols else { return };
            let mut found = lenses(&symbols);
            let ending = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_owned();
            let text = this.read_with(cx, |this, _| {
                this.open.iter().find(|f| f.path == path).map(|f| f.seen.clone())
            });
            let text = text.ok().flatten().unwrap_or_default();
            for (line, _) in debil_core::debug::plan::marked_tests(&ending, &text) {
                if !found.iter().any(|lens| lens.at.line + 1 == line) {
                    let row = line as usize - 1;
                    let at = Position::new(line - 1, 0);
                    found.push(Lens { row, at, test: None, can_debug: false, bare: true });
                }
            }
            found.sort_by_key(|lens| lens.row);
            if found.len() > MOST {
                found.clear();
            }
            let tests = cx.background_spawn({
                let (path, places) = (path.clone(), found.iter().map(|lens| lens.at.line + 1));
                let places: Vec<u32> = places.collect();
                async move {
                    let root = root.filter(|root| path.starts_with(root));
                    let Some(root) = root else { return vec![] };
                    let found = debil_core::debug::tests(&root, &path, &places).unwrap_or_default();
                    let can = |line: &String| debil_core::debug::plan::read(line, &root).is_ok();
                    let found = found.into_iter().map(|test| (test.as_ref().is_some_and(can), test));
                    found.collect()
                }
            });
            for (lens, test) in found.iter_mut().zip(tests.await) {
                (lens.can_debug, lens.test) = test;
            }
            found.retain(|lens| !lens.bare || lens.test.is_some());
            let _ = this.update(cx, |this, cx| {
                let index = this.open.iter().position(|f| f.path == path);
                if let Some(index) = index.filter(|at| this.open[*at].lenses != found) {
                    this.open[index].lenses = found;
                    this.show_marks(index, cx);
                    cx.notify();
                }
            });
        });
    }

    fn use_lens(
        &mut self,
        at: Position,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let (path, text) = (file.path.clone(), file.seen.clone());
        // The text may be another one than when the buttons were made.
        let Some(answer) = self.ask_symbols(&path, cx) else {
            return self.say(Level::Info, "The language server does not run any more.", cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let symbols = match answer {
                    Ok(symbols) => symbols,
                    Err(error) => return this.say(Level::Warning, error, cx),
                };
                let file = this.open.get(this.active);
                let same = file.filter(|f| f.path == path && f.seen == text);
                let (Some(file), Some((_, range))) = (same, around(&symbols, at)) else {
                    return;
                };
                let text = file.editor.read(cx).text();
                let range = text.position_to_offset(&range.start)..text.position_to_offset(&range.end);
                this.do_with(what, range, window, cx);
            });
        })
        .detach();
    }
}

/// The buttons, where the editor has the functions.
pub(crate) fn buttons(file: &OpenFile, ends: Vec<Option<Outcome>>, view: WeakEntity<EditorView>) -> impl IntoElement + use<> {
    let (editor, lenses) = (file.editor.clone(), file.lenses.clone());
    let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let state = editor.read(cx);
        let height = state.line_height().unwrap_or(px(20.));
        let text = state.text();
        let mut places = Vec::new();
        for (index, lens) in lenses.iter().enumerate() {
            let Some(row) = state.row_bounds(lens.row) else {
                continue;
            };
            let line = text.slice_line(lens.row).to_string();
            let blank = line.len() - line.trim_start().len();
            let start = text.line_start_offset(lens.row) + blank;
            let top = row.top() - height;
            if let Some(at) = state.range_to_bounds(&(start..start))
                && top >= bounds.top()
                && top + height <= bounds.bottom()
                // Beside the line numbers there is nothing to be covered.
                && at.left() > row.left()
            {
                places.push((index, point(at.left(), top)));
            }
        }
        let mut shown = Vec::new();
        for (index, at) in places {
            let mut row = one(index, &lenses[index], ends.get(index).copied().flatten(), height, &view, cx);
            row.layout_as_root(AvailableSpace::min_size(), window, cx);
            row.prepaint_at(at, window, cx);
            shown.push(row);
        }
        shown
    };
    canvas(prepaint, |bounds, shown: Vec<AnyElement>, window, cx| {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for mut row in shown {
                row.paint(window, cx);
            }
        });
    })
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn one(
    index: usize,
    lens: &Lens,
    end: Option<Outcome>,
    height: Pixels,
    view: &WeakEntity<EditorView>,
    cx: &App,
) -> AnyElement {
    let p = palette(cx);
    let at = lens.at;
    let button = |id: &'static str, label: &'static str| {
        div()
            .id((id, index))
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .hover(|style| style.text_color(p.blue))
            .child(label)
    };
    let act = |id: &'static str, label: &'static str, what: &'static str| {
        let view = view.clone();
        button(id, label).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.use_lens(at, what, window, cx));
        })
    };
    h_flex()
        .h(height)
        .items_center()
        .gap_3()
        .font_family(cx.theme().font_family.clone())
        .text_size(scaled(11.5))
        .text_color(p.faint)
        .children(end.map(|end| {
            let (icon, color) = match end {
                Outcome::Failed => (IconName::CircleX, p.red),
                Outcome::Passed => (IconName::CircleCheck, p.green),
                Outcome::Skipped => (IconName::CircleMinus, p.faint),
            };
            Icon::new(icon).xsmall().text_color(color)
        }))
        .when_some(lens.test.clone(), |this, command| {
            let view = view.clone();
            this.child(button("lens-run", "Run").on_click(move |_, window, cx| {
                let command = command.clone();
                let _ = view.update(cx, |this, cx| this.run_tests(command, true, window, cx));
            }))
        })
        .when_some(lens.test.clone().filter(|_| lens.can_debug), |this, command| {
            let view = view.clone();
            this.child(button("lens-debug", "Debug").on_click(move |_, window, cx| {
                let command = command.clone();
                let _ = view.update(cx, |this, cx| {
                    this.debug
                        .update(cx, |panel, cx| panel.set_command(command, window, cx));
                    this.start_debug(window, cx);
                });
            }))
        })
        .when(!lens.bare, |this| {
            this.child(act("lens-explain", "Explain", "explain"))
                .child(act("lens-refactor", "Refactor", "refactor"))
                .child(act("lens-comment", "Describe", "comment"))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::lenses;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn functions_inside_of_functions_have_none() {
        let symbol = |name: &str, kind: u64, line: u64, children: serde_json::Value| {
            json!({
                "name": name, "kind": kind, "children": children,
                "range": { "start": { "line": line, "character": 0 }, "end": { "line": line + 9, "character": 1 } },
                "selectionRange": { "start": { "line": line + 1, "character": 4 }, "end": { "line": line + 1, "character": 8 } },
            })
        };
        let inner = symbol("inner", 12, 6, json!([]));
        let method = symbol("method", 6, 5, json!([inner]));
        let field = symbol("field", 8, 4, json!([]));
        let class = symbol("Class", 5, 3, json!([field, method]));
        let found = lenses(&json!([class, symbol("main", 12, 20, json!([]))]));
        let rows = found.iter().map(|lens| (lens.row, lens.at.line));
        assert_eq!(rows.collect::<Vec<_>>(), [(3, 4), (5, 6), (20, 21)]);
        // Servers that do not know the form with children.
        let flat = json!([{ "name": "f", "kind": 12, "location": { "range": {
            "start": { "line": 2, "character": 0 }, "end": { "line": 4, "character": 0 } } } }]);
        assert_eq!(lenses(&flat).len(), 1);
        assert_eq!(lenses(&serde_json::Value::Null), []);
    }
}
