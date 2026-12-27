//! Moving, copying, deleting and commenting whole lines.

use crate::editor::EditorView;
use debil_core::event::Level;
use gpui_kit::*;
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    MoveUp,
    MoveDown,
    CopyUp,
    CopyDown,
    Delete,
    Comment,
}

/// What to put in place of which bytes, and what is selected then.
#[derive(Debug, PartialEq)]
struct Change {
    range: Range<usize>,
    text: String,
    selected: Range<usize>,
}

fn block(text: &str, selected: &Range<usize>) -> Range<usize> {
    let start = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
    let last = match selected.end > selected.start && text[..selected.end].ends_with('\n') {
        true => selected.end - 1,
        false => selected.end,
    };
    let end = text[last..].find('\n').map_or(text.len(), |at| last + at);
    start..end
}

fn change(text: &str, selected: Range<usize>, what: Line, mark: &str) -> Option<Change> {
    let Range { start, end } = block(text, &selected);
    let lines = &text[start..end];
    let by =
        |n: isize| selected.start.saturating_add_signed(n)..selected.end.saturating_add_signed(n);
    Some(match what {
        Line::MoveUp => {
            let above = text[..start.checked_sub(1)?]
                .rfind('\n')
                .map_or(0, |at| at + 1);
            Change {
                range: above..end,
                text: format!("{lines}\n{}", &text[above..start - 1]),
                selected: by(above as isize - start as isize),
            }
        }
        Line::MoveDown => {
            let rest = text[end..].strip_prefix('\n')?;
            let below = rest.split('\n').next().unwrap_or_default();
            let selected = by(below.len() as isize + 1);
            Change {
                range: start..end + 1 + below.len(),
                text: format!("{below}\n{lines}"),
                selected: selected.start..selected.end.min(text.len()),
            }
        }
        Line::CopyUp | Line::CopyDown => Change {
            range: end..end,
            text: format!("\n{lines}"),
            selected: by(match what {
                Line::CopyDown => lines.len() as isize + 1,
                _ => 0,
            }),
        },
        Line::Delete => {
            let range = match end < text.len() {
                true => start..end + 1,
                false => start.saturating_sub(1)..end,
            };
            let at = match range.start == start {
                true => start,
                false => text[..range.start].rfind('\n').map_or(0, |at| at + 1),
            };
            Change {
                range,
                text: String::new(),
                selected: at..at,
            }
        }
        Line::Comment => {
            let full = || lines.split('\n').filter(|line| !line.trim().is_empty());
            let deep = |line: &str| line.len() - line.trim_start().len();
            let least = full().map(deep).min().unwrap_or_default();
            let on = full().count() > 0 && full().all(|line| line.trim_start().starts_with(mark));
            let single = !lines.contains('\n');
            let turned = lines.split('\n').map(|line| match line.trim().is_empty() {
                true if !single => line.to_owned(),
                _ if on => {
                    let (space, rest) = line.split_at(deep(line));
                    let rest = &rest[mark.len()..];
                    format!("{space}{}", rest.strip_prefix(' ').unwrap_or(rest))
                }
                _ => format!("{}{mark} {}", &line[..least], &line[least..]),
            });
            let new = turned.collect::<Vec<_>>().join("\n");
            let selected = match selected.is_empty() {
                false => start..start + new.len(),
                true => {
                    let grown = new.len() as isize - lines.len() as isize;
                    let at = match selected.start >= start + least {
                        true => selected
                            .start
                            .saturating_add_signed(grown)
                            .max(start + least),
                        false => selected.start,
                    };
                    let at = at.min(start + new.len());
                    at..at
                }
            };
            Change {
                range: start..end,
                text: new,
                selected,
            }
        }
    })
}

fn mark_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let kind = name.rsplit('.').next()?;
    Some(match kind {
        "rs" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "go" | "c" | "h"
        | "cc" | "cpp" | "cxx" | "hpp" | "java" | "kt" | "kts" | "swift" | "dart" | "cs"
        | "scss" | "less" | "php" | "zig" | "proto" | "jsonc" | "gradle" | "groovy" | "scala" => {
            "//"
        }
        "py" | "pyi" | "sh" | "bash" | "zsh" | "fish" | "rb" | "toml" | "yaml" | "yml" | "pl"
        | "r" | "nix" | "tf" | "cmake" | "conf" | "env" | "gitignore" | "dockerignore"
        | "dockerfile" | "makefile" | "justfile" | "ex" | "exs" | "jl" | "graphql" => "#",
        "sql" | "lua" | "hs" | "elm" => "--",
        _ => return None,
    })
}

impl EditorView {
    pub(crate) fn change_lines(&mut self, what: Line, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.open.get(self.active);
        let file = file.filter(|f| f.editor.focus_handle(cx).is_focused(window));
        let Some((editor, path)) = file.map(|f| (f.editor.clone(), f.path.clone())) else {
            return cx.propagate();
        };
        let Some(mark) = mark_of(&path).or((what != Line::Comment).then_some("")) else {
            let text = "Lines of this kind of file cannot be made comments.";
            return self.say(Level::Info, text, cx);
        };
        editor.update(cx, |editor, cx| {
            let text = editor.text().to_string();
            let Some(new) = change(&text, editor.selected_range(), what, mark) else {
                return;
            };
            editor.set_selected_range(new.range, cx);
            editor.replace(new.text, window, cx);
            editor.set_selected_range(new.selected, cx);
        });
    }

    pub(crate) fn step_problem(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.open.get(self.active) else {
            return;
        };
        let here = file.editor.read(cx).cursor_position();
        let problems = self.model.read(cx).languages.problems(&file.path);
        let mut places: Vec<_> = problems.iter().map(|p| p.range.start).collect();
        places.sort();
        let next = match back {
            false => places.iter().find(|at| **at > here).or(places.first()),
            true => places.iter().rfind(|at| **at < here).or(places.last()),
        };
        match next.copied() {
            Some(place) => self.go_to(Some(place), window, cx),
            None => self.say(Level::Info, "No problems in this file.", cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[` and `]` are the ends of what is selected, `|` is a cursor.
    fn after(marked: &str, what: Line) -> Option<String> {
        let marked = marked.replace('|', "[]");
        let (start, end) = (marked.find('[').unwrap(), marked.find(']').unwrap() - 1);
        let text = marked.replace(['[', ']'], "");
        let new = change(&text, start..end, what, "//")?;
        let mut out = text;
        out.replace_range(new.range, &new.text);
        out.insert(new.selected.end, ']');
        out.insert(new.selected.start, '[');
        Some(out.replace("[]", "|"))
    }

    #[::core::prelude::v1::test]
    fn lines_move_with_the_cursor() {
        let up = |text| after(text, Line::MoveUp);
        let down = |text| after(text, Line::MoveDown);
        assert_eq!(up("a\nb|b\nc").unwrap(), "b|b\na\nc");
        assert_eq!(down("a\nb|b\nc").unwrap(), "a\nc\nb|b");
        assert_eq!(up("a\n[b\nc\n]d").unwrap(), "[b\nc\n]a\nd");
        assert_eq!(down("[a\nb\n]c").unwrap(), "c\n[a\nb]");
        assert_eq!(down("a|\n").unwrap(), "\na|");
        assert_eq!((up("a|\nb"), down("a\nb|")), (None, None));
    }

    #[::core::prelude::v1::test]
    fn lines_are_copied_and_deleted() {
        assert_eq!(after("a|b\nc", Line::CopyDown).unwrap(), "ab\na|b\nc");
        assert_eq!(after("a|b\nc", Line::CopyUp).unwrap(), "a|b\nab\nc");
        assert_eq!(after("a\nb|\nc", Line::Delete).unwrap(), "a\n|c");
        assert_eq!(after("a\nb|", Line::Delete).unwrap(), "|a");
        assert_eq!(after("ä|", Line::Delete).unwrap(), "|");
    }

    #[::core::prelude::v1::test]
    fn comments_come_and_go() {
        let turn = |text| after(text, Line::Comment).unwrap();
        assert_eq!(turn("  a|b"), "  // a|b");
        assert_eq!(turn("  // a|b"), "  a|b");
        assert_eq!(turn("|  ab"), "|  // ab");
        assert_eq!(turn("  //|"), "  |");
        assert_eq!(turn("[  a\n\n    b]"), "[  // a\n\n  //   b]");
        assert_eq!(turn("[  // a\n\n  //   b]"), "[  a\n\n    b]");
        assert_eq!(turn("[// a\nb]"), "[// // a\n// b]");
    }
}
