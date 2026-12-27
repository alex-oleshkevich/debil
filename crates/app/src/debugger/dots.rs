//! The breakpoints of one open file, beside its line numbers, and the line where it stands.

use crate::edit::Edit;
use crate::theme::palette;
use debil_core::debug::{Hub, Placed, Point, State, takes_points};
use gpui_kit::component::input::{
    InlayHintProvider, LineDecoration, LineDecorationProvider, Rope, RopeExt as _,
};
use gpui_kit::*;
use lsp_types::{InlayHint, InlayHintLabel, Position};
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

pub const POINT: &str = "debil/point.svg";
pub const HOLLOW: &str = "debil/point-hollow.svg";
pub const ASKS: &str = "debil/point-asks.svg";
pub const SAYS: &str = "debil/point-says.svg";
pub const HERE: &str = "debil/here.svg";

/// Pictures of our own, for what the set of the kit does not have.
pub fn picture(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        POINT => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" fill="currentColor"/></svg>"#,
        HOLLOW => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="6.8" fill="none" stroke="currentColor" stroke-width="2.4"/></svg>"#,
        ASKS => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" fill-rule="evenodd" d="M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16ZM7.6 9h8.8v2H7.6V9Zm0 4h8.8v2H7.6v-2Z"/></svg>"#,
        SAYS => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M12 2.5 21.5 12 12 21.5 2.5 12Z"/></svg>"#,
        HERE => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M3 7h9V3l10 9-10 9v-4H3Z"/></svg>"#,
        _ => return None,
    })
}

#[derive(Default, PartialEq)]
struct Seen {
    points: Vec<(Point, Option<Placed>)>,
    /// Something runs, so a point that was not placed means that it does not work.
    on: bool,
    /// The line it stands at, and whether it is the innermost call.
    here: Option<(u32, bool)>,
    /// The line whose gutter the pointer is over, from 0.
    over: Option<usize>,
}

pub struct Dots {
    pub file: PathBuf,
    takes: bool,
    seen: RefCell<Seen>,
}

impl Dots {
    pub fn new(file: &Path) -> Rc<Self> {
        Rc::new(Self {
            file: file.into(),
            takes: takes_points(file),
            seen: RefCell::default(),
        })
    }

    pub fn takes(&self) -> bool {
        self.takes
    }

    /// Reads everything again. Gives whether it looks different now.
    pub fn refresh(&self, hub: &Arc<Hub>, folder: Option<&Path>) -> bool {
        if !self.takes {
            return false;
        }
        let look = folder.map(|folder| hub.look(folder)).unwrap_or_default();
        let points = hub.points(&self.file);
        let mut placed = look.placed.get(&self.file).cloned().unwrap_or_default();
        if placed.len() != points.len() {
            placed.clear();
        }
        let mut placed = placed.into_iter();
        let points = points.into_iter().map(|point| (point, placed.next()));
        let at = look.frames.iter().position(|f| Some(f.id) == look.frame);
        let here = at.filter(|_| look.state == State::Paused).and_then(|at| {
            let frame = &look.frames[at];
            (frame.path.as_deref() == Some(&*self.file)).then_some((frame.line, at == 0))
        });
        let new = Seen {
            points: points.collect(),
            on: look.is_on(),
            here,
            over: self.seen.borrow().over,
        };
        let differs = *self.seen.borrow() != new;
        *self.seen.borrow_mut() = new;
        differs
    }

    pub fn hover(&self, row: Option<usize>) -> bool {
        let row = row.filter(|_| self.takes);
        std::mem::replace(&mut self.seen.borrow_mut().over, row) != row
    }

    /// The line a point was made for, if the debugger has put it on another one.
    pub fn asked(&self, line: u32) -> u32 {
        let seen = self.seen.borrow();
        let moved = seen.points.iter().filter(|_| seen.on).find(|(_, placed)| {
            placed.as_ref().and_then(|placed| placed.line) == Some(line)
        });
        moved.map_or(line, |(point, _)| point.line)
    }

    /// Moves the points with the text they stand at.
    pub fn edited(&self, edit: &Edit, hub: &Arc<Hub>) {
        if !self.takes {
            return;
        }
        let points = hub.points(&self.file);
        if points.is_empty() {
            return;
        }
        let moved = points.iter().filter_map(|point| {
            let line = edit.line(point.line)?;
            Some(Point {
                line,
                ..point.clone()
            })
        });
        hub.set_points(&self.file, moved.collect());
    }
}

/// The values of variables, after the lines that name them.
#[derive(Default)]
pub struct Beside(RefCell<Vec<(usize, String)>>);

impl Beside {
    pub fn set(&self, new: Vec<(usize, String)>) -> bool {
        let differs = *self.0.borrow() != new;
        *self.0.borrow_mut() = new;
        differs
    }
}

impl InlayHintProvider for Beside {
    fn inlay_hints(
        &self,
        text: &Rope,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Task<anyhow::Result<Vec<InlayHint>>> {
        let all = self.0.borrow();
        let all = all.iter().filter(|(row, _)| *row < text.lines_len()).map(|(row, label)| {
            let end = text.offset_to_position(text.line_end_offset(*row));
            InlayHint {
                position: Position::new(*row as u32, end.character),
                label: InlayHintLabel::String(format!("    {label}")),
                kind: None,
                text_edits: None,
                tooltip: None,
                padding_left: None,
                padding_right: None,
                data: None,
            }
        });
        Task::ready(Ok(all.collect()))
    }
}

impl LineDecorationProvider for Dots {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let p = palette(cx);
        let seen = self.seen.borrow();
        let mut all = Vec::new();
        let mut taken = Vec::new();
        for (point, placed) in &seen.points {
            let placed = placed.as_ref().filter(|_| seen.on);
            let line = placed.and_then(|p| p.line).unwrap_or(point.line);
            let row = line.saturating_sub(1) as usize;
            taken.push(row);
            if !rows.contains(&row) {
                continue;
            }
            let picture = match point {
                Point { off: true, .. } => HOLLOW,
                Point { message, .. } if !message.is_empty() => SAYS,
                Point { condition, hits, .. } if !condition.is_empty() || !hits.is_empty() => ASKS,
                _ => POINT,
            };
            let works = placed.is_none_or(|p| p.verified);
            let (picture, color) = match works {
                true => (picture, if point.off { p.faint } else { p.red }),
                false => (HOLLOW, p.faint),
            };
            all.push(LineDecoration::new(row).with_gutter_icon(picture, color));
        }
        if let Some(row) = seen.over.filter(|row| rows.contains(row) && !taken.contains(row)) {
            all.push(LineDecoration::new(row).with_gutter_icon(POINT, p.red.opacity(0.35)));
        }
        if let Some((line, inner)) = seen.here {
            let row = line.saturating_sub(1) as usize;
            let color = if inner { p.orange } else { p.green };
            let mark = LineDecoration::new(row).with_background(color.opacity(0.2));
            all.push(match taken.contains(&row) {
                true => mark,
                false => mark.with_gutter_icon(HERE, color),
            });
        }
        all
    }

    fn has_gutter_icons(&self) -> bool {
        self.takes
    }
}
