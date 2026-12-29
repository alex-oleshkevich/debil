//! What a window has of the programs on a server: the same screens, drawn by itself from what
//! the programs write.

use super::{Look, Proxy, Screen, Size};
use crate::calls::Bytes;
use alacritty_terminal::event::{Event, EventListener, VoidListener};
use alacritty_terminal::grid::{Charsets, Cursor, Dimensions as _, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Color, CursorShape, NamedColor, Processor, StandardCharset, StdSyncHandler,
};
use alacritty_terminal::vte::{Params, Parser, Perform};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::watch;

/// How much a window may be behind before it gets the screen anew.
const MOST_KEPT: usize = 64 * 1024;
/// Nothing that is not finished yet is longer.
const MOST_HALF: usize = 2 << 20;

pub(super) fn config(history: usize) -> Config {
    Config { scrolling_history: history, ..Config::default() }
}

/// What is new about the program of a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    look: Look,
    /// `said` draws the whole screen, together with this.
    whole: Option<Whole>,
    /// How much the program had written before `said`, or with it if that is everything.
    from: u64,
    said: Bytes,
    typed: u64,
}

impl Piece {
    /// How much there is to send.
    pub fn size(&self) -> usize {
        self.said.0.len()
    }
}

/// What belongs to a screen and cannot be reached by writing to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Whole {
    size: Size,
    cursor: Place,
    saved: Place,
    /// Cells such as half of a wide character: line, column, character and flags.
    odd: Vec<(i32, usize, char, u16)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    line: usize,
    column: usize,
    /// The next character goes to the next line.
    wraps: bool,
}

impl Place {
    fn of(cursor: &Cursor<Cell>) -> Self {
        Self {
            line: cursor.point.line.0.max(0) as usize,
            column: cursor.point.column.0,
            wraps: cursor.input_needs_wrap,
        }
    }

    /// A server may say anything, so it stays on the screen.
    fn give(self, cursor: &mut Cursor<Cell>, size: Size) {
        let line = Line(self.line.min(size.rows.saturating_sub(1)) as i32);
        cursor.point = Point::new(line, Column(self.column.min(size.columns.saturating_sub(1))));
        cursor.input_needs_wrap = self.wraps;
    }
}

/// What the windows have of a program.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    look: Look,
    total: u64,
    anew: u64,
    typed: u64,
}

/// What a terminal does not tell about itself.
#[derive(Clone, Default)]
struct Hidden {
    margins: Option<(u16, u16)>,
    /// The other set of characters is in use.
    shifted: bool,
}

#[derive(Default)]
struct Seen {
    now: Hidden,
    /// As it was when the program began to draw something that is to appear at once.
    before: Option<Hidden>,
    finished: bool,
    /// A control character came, which may stand within a sequence and does not end it.
    control: bool,
    /// It went to its own screen or left it. A copy may not know what the other one was like.
    switched: bool,
}

impl Perform for Seen {
    fn print(&mut self, _: char) {
        self.finished = true;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            // These two end whatever is not complete.
            0x18 | 0x1a => self.finished = true,
            _ => self.control = true,
        }
        match byte {
            0x0e => self.now.shifted = true,
            0x0f => self.now.shifted = false,
            _ => {}
        }
    }

    fn unhook(&mut self) {
        self.finished = true;
    }

    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {
        self.finished = true;
    }

    fn csi_dispatch(&mut self, params: &Params, between: &[u8], _: bool, action: char) {
        self.finished = true;
        let mut numbers = params.iter().map(|param| param.first().copied().unwrap_or_default());
        match (between, action) {
            ([], 'r') => {
                let top = numbers.next().unwrap_or_default().max(1);
                let bottom = numbers.next().filter(|n| *n > 0).unwrap_or(u16::MAX);
                if top < bottom {
                    self.now.margins = Some((top, bottom)).filter(|both| *both != (1, u16::MAX));
                }
            }
            ([b'?'], 'h' | 'l') => {
                for number in numbers {
                    match number {
                        3 => self.now.margins = None,
                        1049 => self.switched = true,
                        2026 if action == 'h' => drop(self.before.get_or_insert(self.now.clone())),
                        2026 => self.before = None,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, between: &[u8], _: bool, byte: u8) {
        self.finished = true;
        if between.is_empty() && byte == b'c' {
            self.now = Hidden::default();
        }
    }
}

/// Follows what a program writes, so that a copy of its screen can be made at any time.
#[derive(Default)]
pub(super) struct Follower {
    parser: Parser,
    seen: Seen,
    /// The end of what was written, if the screen does not show it yet.
    half: Vec<u8>,
    kept: VecDeque<u8>,
    total: u64,
    /// Counts what cannot be followed from the bytes alone.
    anew: u64,
}

impl Follower {
    pub fn wrote(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.half.push(*byte);
            (self.seen.finished, self.seen.control) = (false, false);
            self.parser.advance(&mut self.seen, std::slice::from_ref(byte));
            let shown = self.seen.before.is_none();
            if self.seen.finished && shown || self.half.len() > MOST_HALF {
                self.half.clear();
                // It ends what was before it, and begins something itself.
                if matches!(byte, 0x1b | 0xc2..=0xf4) {
                    self.half.push(*byte);
                }
                self.anew += u64::from(std::mem::take(&mut self.seen.switched));
            } else if self.seen.control && shown {
                self.half.pop();
            }
        }
        self.kept.extend(bytes);
        self.kept.drain(..self.kept.len().saturating_sub(MOST_KEPT));
        self.total += bytes.len() as u64;
    }

    pub fn resized(&mut self) {
        self.seen.now.margins = None;
        self.anew += 1;
    }

    /// What windows that have `known` do not have, and what they have then.
    pub fn piece<T: EventListener>(
        &self,
        look: &Look,
        typed: u64,
        term: &Term<T>,
        known: Option<&Known>,
    ) -> Option<(Piece, Known)> {
        let now = Known { look: look.clone(), total: self.total, anew: self.anew, typed };
        if known == Some(&now) {
            return None;
        }
        let known = known.filter(|known| known.look.number == look.number && known.anew == self.anew);
        let new = known.map(|known| (self.total - known.total) as usize);
        let piece = match new.filter(|new| *new <= self.kept.len()) {
            Some(new) => Piece {
                look: look.clone(),
                whole: None,
                from: self.total - new as u64,
                said: Bytes(self.kept.range(self.kept.len() - new..).copied().collect()),
                typed,
            },
            None => {
                let mut said = drawn(term, self.seen.before.as_ref().unwrap_or(&self.seen.now));
                let whole = Whole {
                    size: size_of(term),
                    cursor: Place::of(&term.grid().cursor),
                    saved: Place::of(&term.grid().saved_cursor),
                    odd: odd(term, &said),
                };
                said.extend(&self.half);
                Piece {
                    look: look.clone(),
                    whole: Some(whole),
                    from: self.total,
                    said: Bytes(said),
                    typed,
                }
            }
        };
        Some((piece, now))
    }
}

fn size_of<T: EventListener>(term: &Term<T>) -> Size {
    Size { columns: term.columns(), rows: term.screen_lines() }
}

/// A tab leaves its mark in an empty cell.
fn plain(c: char) -> char {
    if c.is_control() { ' ' } else { c }
}

/// The cells that are not right after `said` was written.
fn odd<T: EventListener>(term: &Term<T>, said: &[u8]) -> Vec<(i32, usize, char, u16)> {
    let history = term.grid().history_size();
    let mut copy = Term::new(config(history), &size_of(term), VoidListener);
    Processor::<StdSyncHandler>::new().advance(&mut copy, said);
    let first = -(history.min(copy.grid().history_size()) as i32);
    let mut odd = vec![];
    for line in first..term.screen_lines() as i32 {
        for column in 0..term.columns() {
            let at = Point::new(Line(line), Column(column));
            let (cell, other) = (&term.grid()[at], &copy.grid()[at]);
            if (plain(cell.c), cell.flags) != (plain(other.c), other.flags) {
                odd.push((line, column, plain(cell.c), cell.flags.bits()));
            }
        }
    }
    odd
}

/// How a cell looks, as the numbers that tell a terminal so.
fn style(cell: &Cell) -> String {
    let mut all = String::from("0");
    for (flag, number) in [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::DOUBLE_UNDERLINE, "4:2"),
        (Flags::UNDERCURL, "4:3"),
        (Flags::DOTTED_UNDERLINE, "4:4"),
        (Flags::DASHED_UNDERLINE, "4:5"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ] {
        if cell.flags.contains(flag) {
            all += &format!(";{number}");
        }
    }
    let mut add = |color: Color, first: usize| match color {
        Color::Named(name) => match name as usize {
            n @ 0..8 => all += &format!(";{}", first + n),
            n @ 8..16 => all += &format!(";{}", first + 60 + n - 8),
            _ => {}
        },
        Color::Indexed(n) => all += &format!(";{};5;{n}", first + 8),
        Color::Spec(c) => all += &format!(";{};2;{};{};{}", first + 8, c.r, c.g, c.b),
    };
    add(cell.fg, 30);
    add(cell.bg, 40);
    match cell.underline_color() {
        Some(Color::Spec(c)) => all += &format!(";58:2::{}:{}:{}", c.r, c.g, c.b),
        Some(Color::Indexed(n)) => all += &format!(";58:5:{n}"),
        _ => {}
    }
    format!("\x1b[{all}m")
}

/// Writes cells with what is around them.
#[derive(Default)]
struct Pen {
    text: String,
    style: String,
    link: Option<alacritty_terminal::term::cell::Hyperlink>,
    sets: Charsets,
}

impl Pen {
    fn take_style(&mut self, cell: &Cell) {
        let style = style(cell);
        if style != self.style {
            self.text += &style;
            self.style = style;
        }
        let link = cell.hyperlink();
        if link != self.link {
            self.text += &match &link {
                Some(link) => format!("\x1b]8;id={};{}\x1b\\", link.id(), link.uri()),
                None => "\x1b]8;;\x1b\\".into(),
            };
            self.link = link;
        }
    }

    fn cell(&mut self, cell: &Cell) {
        self.take_style(cell);
        self.text.push(plain(cell.c));
        self.text.extend(cell.zerowidth().into_iter().flatten());
    }

    fn take_sets(&mut self, cursor: &Cursor<Cell>) {
        for (index, sign) in
            [(CharsetIndex::G0, '('), (CharsetIndex::G1, ')'), (CharsetIndex::G2, '*'), (CharsetIndex::G3, '+')]
        {
            let set = cursor.charsets[index];
            if set != self.sets[index] {
                let lines = set == StandardCharset::SpecialCharacterAndLineDrawing;
                self.text += &format!("\x1b{sign}{}", if lines { '0' } else { 'B' });
                self.sets[index] = set;
            }
        }
    }
}

/// What makes the screen of another terminal of the same size look and work like this one, but
/// for the places of its cursors.
fn drawn<T: EventListener>(term: &Term<T>, hidden: &Hidden) -> Vec<u8> {
    // ponytail: not the places a program has set for tabs, which hardly any does.
    let (grid, mode) = (term.grid(), *term.mode());
    let mut pen = Pen { text: "\x1bc\x1b[3J".into(), ..Pen::default() };
    if mode.contains(TermMode::ALT_SCREEN) {
        pen.text += "\x1b[?1049h";
    }
    let (first, columns) = (-(grid.history_size() as i32), term.columns());
    let blank = Cell::default();
    let cell = |line: i32, column: usize| &grid[Line(line)][Column(column)];
    let mut wrapped = false;
    for line in first..term.screen_lines() as i32 {
        if line > first && !wrapped {
            // A line that comes in below takes the colour that is in use.
            pen.take_style(&blank);
            pen.text += "\r\n";
        }
        let goes_on = line + 1 < term.screen_lines() as i32 && cell(line, columns - 1).flags.contains(Flags::WRAPLINE);
        let used = (0..columns).rev().find(|column| {
            let mut cell = cell(line, *column).clone();
            cell.flags.remove(Flags::WRAPLINE);
            cell != blank
        });
        // The first cell of a line that goes on brings the cursor there.
        let end = if goes_on || wrapped { columns } else { used.map_or(0, |column| column + 1) };
        for column in 0..end {
            let one = cell(line, column);
            let wide = |at: &Cell| at.flags.contains(Flags::WIDE_CHAR);
            let skipped = match one.flags {
                f if f.contains(Flags::WIDE_CHAR_SPACER) => column > 0 && wide(cell(line, column - 1)),
                f if f.contains(Flags::LEADING_WIDE_CHAR_SPACER) => goes_on && wide(cell(line + 1, 0)),
                _ => false,
            };
            // Half of a wide character would take the place of the next cell.
            let half = wide(one)
                && (column + 1 == columns || !cell(line, column + 1).flags.contains(Flags::WIDE_CHAR_SPACER));
            if half {
                pen.take_style(one);
                pen.text.push(' ');
            } else if !skipped {
                pen.cell(one);
            }
        }
        wrapped = goes_on;
    }
    let colors = term.colors();
    for index in 0..=NamedColor::Cursor as usize {
        if let Some(c) = colors[index] {
            let which = match index {
                0..256 => format!("4;{index}"),
                _ => format!("{}", 10 + index - 256),
            };
            pen.text += &format!("\x1b]{which};rgb:{:02x}/{:02x}/{:02x}\x1b\\", c.r, c.g, c.b);
        }
    }
    if let Some((from, to)) = hidden.margins {
        pen.text += &format!("\x1b[{from};{}r", to.min(term.screen_lines() as u16));
    }
    pen.take_style(&grid.saved_cursor.template);
    pen.take_sets(&grid.saved_cursor);
    pen.text += "\x1b7";
    let usual = TermMode::default();
    for (flag, name) in [
        (TermMode::APP_CURSOR, "?1"),
        (TermMode::LINE_WRAP, "?7"),
        (TermMode::SHOW_CURSOR, "?25"),
        (TermMode::MOUSE_REPORT_CLICK, "?1000"),
        (TermMode::MOUSE_DRAG, "?1002"),
        (TermMode::MOUSE_MOTION, "?1003"),
        (TermMode::FOCUS_IN_OUT, "?1004"),
        (TermMode::UTF8_MOUSE, "?1005"),
        (TermMode::SGR_MOUSE, "?1006"),
        (TermMode::ALTERNATE_SCROLL, "?1007"),
        (TermMode::URGENCY_HINTS, "?1042"),
        (TermMode::BRACKETED_PASTE, "?2004"),
        (TermMode::LINE_FEED_NEW_LINE, "20"),
        (TermMode::ORIGIN, "?6"),
    ] {
        if mode.contains(flag) != usual.contains(flag) {
            pen.text += &format!("\x1b[{name}{}", if mode.contains(flag) { 'h' } else { 'l' });
        }
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        pen.text += "\x1b=";
    }
    let style = term.cursor_style();
    if style != Config::default().default_cursor_style {
        let number = match style.shape {
            CursorShape::Underline => 4,
            CursorShape::Beam => 6,
            _ => 2,
        };
        pen.text += &format!("\x1b[{} q", number - i32::from(style.blinking));
    }
    pen.take_style(&grid.cursor.template);
    if mode.contains(TermMode::INSERT) {
        pen.text += "\x1b[4h";
    }
    pen.take_sets(&grid.cursor);
    if hidden.shifted {
        pen.text.push('\x0e');
    }
    pen.text.into_bytes()
}

struct Shown {
    look: Look,
    screen: Screen,
    parser: Processor<StdSyncHandler>,
    total: u64,
    typed: u64,
    /// What it wants from its terminal. The server has answered it.
    asked: UnboundedReceiver<Event>,
    copied: Option<String>,
}

impl Shown {
    fn new(look: Look, size: Size, history: usize) -> Self {
        let (asks, asked) = unbounded_channel();
        let proxy = Proxy(asks);
        Self {
            look,
            screen: Arc::new(FairMutex::new(Term::new(config(history), &size, proxy))),
            parser: Processor::new(),
            total: 0,
            typed: 0,
            asked,
            copied: None,
        }
    }
}

/// The programs of all sessions, wherever they run.
pub struct Screens {
    all: Mutex<HashMap<String, Shown>>,
    changed: watch::Sender<u64>,
    drawn: watch::Sender<u64>,
    history: usize,
}

impl Screens {
    /// With so many lines above each screen.
    pub fn new(history: usize) -> Arc<Self> {
        Arc::new(Self {
            history,
            all: Mutex::default(),
            changed: watch::Sender::new(0),
            drawn: watch::Sender::new(0),
        })
    }

    fn all(&self) -> MutexGuard<'_, HashMap<String, Shown>> {
        self.all.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Changes when a program starts, ends or is handed over.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Changes with everything a program draws.
    pub fn watch_screens(&self) -> watch::Receiver<u64> {
        self.drawn.subscribe()
    }

    pub fn look(&self, session: &str) -> Option<Look> {
        self.all().get(session).map(|one| one.look.clone())
    }

    pub fn screen(&self, session: &str) -> Option<Screen> {
        self.all().get(session).map(|one| one.screen.clone())
    }

    /// What a program has put into the clipboard since somebody asked for it.
    pub fn copied(&self, session: &str) -> Option<String> {
        self.all().get_mut(session)?.copied.take()
    }

    /// `None` if the program and its screen are gone.
    pub fn take(&self, session: &str, piece: Option<Piece>) {
        let mut all = self.all();
        let Some(piece) = piece else {
            all.remove(session);
            drop(all);
            self.changed.send_modify(|n| *n += 1);
            return;
        };
        let known = all.get(session).filter(|one| one.look.number == piece.look.number);
        let changed = known.is_none_or(|one| one.look != piece.look);
        match (known.is_some(), &piece.whole) {
            (true, _) => {}
            (false, Some(whole)) => {
                all.insert(session.into(), Shown::new(piece.look.clone(), whole.size, self.history));
            }
            (false, None) => return log::error!("the beginning of a terminal app is missing"),
        }
        let Some(one) = all.get_mut(session) else { return };
        one.look = piece.look;
        {
            let mut term = one.screen.lock();
            // Some of it may be here already, from when this window came.
            let mut new = &piece.said.0[..];
            match &piece.whole {
                Some(whole) => {
                    one.parser = Processor::new();
                    term.resize(whole.size);
                    one.total = piece.from;
                }
                None => {
                    let known = one.total.saturating_sub(piece.from) as usize;
                    new = new.get(known..).unwrap_or_default();
                    one.total += new.len() as u64;
                }
            }
            one.parser.advance(&mut *term, new);
            if let Some(whole) = &piece.whole {
                let (size, grid) = (size_of(&*term), term.grid_mut());
                whole.cursor.give(&mut grid.cursor, size);
                whole.saved.give(&mut grid.saved_cursor, size);
                let lines = -(grid.history_size() as i32)..size.rows as i32;
                for (line, column, c, flags) in &whole.odd {
                    if lines.contains(line) && *column < size.columns {
                        let cell = &mut grid[Line(*line)][Column(*column)];
                        (cell.c, cell.flags) = (plain(*c), Flags::from_bits_truncate(*flags));
                    }
                }
            }
            while let Ok(event) = one.asked.try_recv() {
                // A screen that is drawn anew says again what was said before.
                if let (Event::ClipboardStore(_, text), None) = (event, &piece.whole) {
                    one.copied = Some(text);
                }
            }
            // What the agent types is worth to be seen.
            if std::mem::replace(&mut one.typed, piece.typed) != piece.typed {
                term.scroll_display(Scroll::Bottom);
            }
        }
        drop(all);
        if changed {
            self.changed.send_modify(|n| *n += 1);
        }
        self.drawn.send_modify(|n| *n += 1);
    }

    /// The server of these sessions started anew, and knows nothing of what ran there.
    pub fn lose(&self, gone: impl Fn(&str) -> bool) {
        for (_, one) in self.all().iter_mut().filter(|(id, one)| one.look.end.is_none() && gone(id)) {
            one.look.taken = false;
            one.look.end = Some("Stopped with its server".into());
        }
        self.changed.send_modify(|n| *n += 1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::HISTORY;
    use super::super::screen::shot;
    use super::*;

    struct Real {
        term: Term<VoidListener>,
        parser: Processor<StdSyncHandler>,
        follower: Follower,
    }

    impl Real {
        fn new(columns: usize, rows: usize) -> Self {
            Self {
                term: Term::new(config(HISTORY), &Size { columns, rows }, VoidListener),
                parser: Processor::new(),
                follower: Follower::default(),
            }
        }

        fn write(&mut self, bytes: &[u8]) {
            self.parser.advance(&mut self.term, bytes);
            self.follower.wrote(bytes);
        }

        fn piece(&self, known: &mut Option<Known>) -> Option<Piece> {
            let look = Look {
                number: 1,
                command: "x".into(),
                size: Size::default(),
                light: false,
                agent: false,
                used: false,
                taken: false,
                end: None,
            };
            let (piece, now) = self.follower.piece(&look, 0, &self.term, known.as_ref())?;
            *known = Some(now);
            Some(piece)
        }
    }

    fn same<A: EventListener, B: EventListener>(real: &Term<A>, copy: &Term<B>, about: &str) {
        assert_eq!(shot(real), shot(copy), "{about}");
        assert_eq!(real.mode(), copy.mode(), "{about}");
        let (a, b) = (real.grid(), copy.grid());
        assert_eq!(a.history_size(), b.history_size(), "{about}");
        for line in -(a.history_size() as i32)..real.screen_lines() as i32 {
            for column in 0..real.columns() {
                let (a, b) = (&a[Line(line)][Column(column)], &b[Line(line)][Column(column)]);
                // A tab leaves its mark in an empty place, which looks the same.
                let shown = |c: char| if c == '\t' { ' ' } else { c };
                let (own, other) = (shown(a.c), shown(b.c));
                assert_eq!((own, a.fg, a.bg, a.flags), (other, b.fg, b.bg, b.flags), "{about}: {line}, {column}");
            }
        }
        assert_eq!(a.cursor.point, b.cursor.point, "{about}");
        assert_eq!(a.cursor.input_needs_wrap, b.cursor.input_needs_wrap, "{about}");
        assert_eq!(a.cursor.template.fg, b.cursor.template.fg, "{about}");
        assert_eq!(real.cursor_style(), copy.cursor_style(), "{about}");
        for index in 0..=NamedColor::Cursor as usize {
            assert_eq!(real.colors()[index], copy.colors()[index], "{about}");
        }
    }

    /// Numbers that are the same each time.
    fn chance(state: &mut u64, below: usize) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state % below as u64) as usize
    }

    #[test]
    fn a_copy_that_comes_at_any_time_shows_the_same() {
        const PARTS: &[&str] = &[
            "a", "word ", "a longer text that goes on ", "\r\n", "\n", "\r", "\x08", "\t", "漢字", "e\u{301}", "é",
            "\x1b[31m", "\x1b[1;4;44m", "\x1b[38;5;200;48;2;1;2;3m", "\x1b[0m", "\x1b[7m", "\x1b[4:3m",
            "\x1b[2;7r", "\x1b[r", "\x1b[3;4H", "\x1b[H", "\x1b[8;19H", "\x1b[A", "\x1bM", "\x1bD", "\x1b[2L",
            "\x1b[M", "\x1b[3@", "\x1b[2P", "\x1b[J", "\x1b[K", "\x1b[2J", "\x1b[3S", "\x1b[T", "\x1b7", "\x1b8",
            "\x1b[?1049h", "\x1b[?1049l", "\x1b[?25l", "\x1b[?25h", "\x1b[?1h", "\x1b[?1002h\x1b[?1006h",
            "\x1b[?7l", "\x1b[?7h", "\x1b[?6h", "\x1b[?6l", "\x1b[4h", "\x1b[4l", "\x1b[?2004h", "\x1b(0", "\x1b(B",
            "\x1b)0", "\x0e", "\x0f", "qqx", "\x1b[?2026h", "\x1b[?2026l", "\x1b]4;5;rgb:10/20/30\x1b\\",
            "\x1b]11;rgb:01/02/03\x07", "\x1b]2;title\x07", "\x1b[5 q", "\x1bP+q\x1b\\", "\x1bc", "\x1b=",
        ];
        for seed in 1..400u64 {
            let mut state = seed * 0x9e37_79b9;
            let mut real = Real::new(20, 8);
            let screens = Screens::new(HISTORY);
            let mut known = None;
            for step in 0..60 {
                let text: String = (0..6).map(|_| PARTS[chance(&mut state, PARTS.len())]).collect();
                // The pieces end anywhere, also within a character.
                let middle = chance(&mut state, text.len() + 1);
                real.write(&text.as_bytes()[..middle]);
                // Now and then a window comes for the first time.
                if chance(&mut state, 4) == 0 {
                    known = None;
                }
                // Nothing may have been written yet.
                if let Some(piece) = real.piece(&mut known) {
                    screens.take("s", Some(piece));
                }
                let copy = screens.screen("s").unwrap();
                real.write(&text.as_bytes()[middle..]);
                if let Some(piece) = real.piece(&mut known) {
                    screens.take("s", Some(piece));
                }
                same(&real.term, &copy.lock(), &format!("{seed}, {step}: {text:?}"));
            }
        }
    }

    #[test]
    fn a_copy_that_comes_within_a_sequence_goes_on_with_it() {
        const ALL: &[&[u8]] = &[
            b"a\x1bP+q\x1b\\b",
            b"a\x1b]2;title\x1b\\b",
            b"a\x1b[3\r\n1mb",
            b"a\x1b[3\x181mb",
            b"a\xe6\x1b[31mb",
            b"a\xe6\xc3\xa9b",
            b"a\xe6\nb",
        ];
        for all in ALL {
            for middle in 0..=all.len() {
                let mut real = Real::new(20, 4);
                let screens = Screens::new(HISTORY);
                let mut known = None;
                real.write(&all[..middle]);
                screens.take("s", real.piece(&mut known));
                real.write(&all[middle..]);
                if let Some(piece) = real.piece(&mut known) {
                    screens.take("s", Some(piece));
                }
                let copy = screens.screen("s").unwrap();
                same(&real.term, &copy.lock(), &format!("{middle}: {}", all.escape_ascii()));
            }
        }
    }

    #[test]
    fn a_window_that_is_behind_gets_everything() {
        let mut real = Real::new(20, 4);
        let mut known = None;
        let screens = Screens::new(HISTORY);
        real.write(b"one\r\n");
        screens.take("s", real.piece(&mut known));
        assert_eq!(real.piece(&mut known), None);
        real.write(b"two\r\n");
        let piece = real.piece(&mut known).unwrap();
        assert_eq!((&piece.whole, &piece.said.0[..]), (&None, &b"two\r\n"[..]));
        // It had this already when it came.
        screens.take("s", Some(piece.clone()));
        screens.take("s", Some(piece));
        same(&real.term, &screens.screen("s").unwrap().lock(), "twice");
        for n in 0..20_000 {
            real.write(format!("line {n}\r\n").as_bytes());
        }
        let piece = real.piece(&mut known).unwrap();
        assert!(piece.whole.is_some() && piece.said.0.len() < 30_000);
        screens.take("s", Some(piece));
        real.term.resize(Size { columns: 9, rows: 6 });
        real.follower.resized();
        real.write(b"and a longer one");
        screens.take("s", real.piece(&mut known));
        same(&real.term, &screens.screen("s").unwrap().lock(), "another size");
        real.write(b"\x1b]52;c;aGVsbG8=\x07");
        screens.take("s", real.piece(&mut known));
        assert_eq!(screens.copied("s").as_deref(), Some("hello"));
        assert_eq!(screens.copied("s"), None);
        screens.lose(|id| id == "s");
        assert!(screens.look("s").unwrap().end.unwrap().contains("server"));
        screens.take("s", None);
        assert!(screens.look("s").is_none());
    }
}
