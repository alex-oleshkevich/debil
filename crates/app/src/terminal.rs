//! A shell in a folder, below the editor.

use crate::model::Model;
use crate::question::prompt_text;
use crate::ui::{busy, quiet};
use crate::{AddToChat, CopyText, InlineCommand, PasteText};
use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Point as Cell, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use debil_core::assist;
use debil_core::calls::Bytes;
use debil_core::doings::Doing;
use debil_core::event::Level;
use debil_core::server::{self, Ask, Do, server_of};
use debil_core::tui::keys::{Held, mouse_bytes};
use debil_core::tui::{self, Proxy, screen};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Theme, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const PADDING: Pixels = px(8.);
/// Around the screen of a terminal app, whose edge is outside of its cells.
const MARGIN: Pixels = px(14.);
/// Lines of output that `@terminal` stands for.
const RECENT: i32 = 200;
/// How long a shell may take to be ready for several lines.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a command waits for the prompt of a new shell.
const READY: std::time::Duration = std::time::Duration::from_millis(1500);

/// Puts text into the message box that belongs to the terminal.
pub type ToChat = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Takes what is typed and how large the screen is.
type Sender = Rc<dyn Fn(Msg)>;

/// What a terminal app has and a shell has not: a size and colours of its own.
struct Stage {
    look: tui::Look,
    theme: Theme,
    /// How many cells there is room for at the usual size of the text.
    room: tui::Size,
    kept: Option<Kept>,
    hint: Hint,
}

/// How to select text in a program that takes the mouse. Told once, at the first try.
#[derive(Clone, Copy, PartialEq)]
enum Hint {
    Waits,
    Shown,
    Told,
}

/// A shell that runs on a server.
struct Far {
    name: String,
    /// It was there, so when it is not any more, it has ended.
    begun: bool,
}

/// A screen to compare with.
struct Kept {
    size: tui::Size,
    shot: screen::Shot,
    pieces: Vec<Piece>,
    ground: Hsla,
    light: bool,
}

/// The largest cell with which the whole grid is seen, and its part of the usual one.
fn shrunk(room: Size<Pixels>, cell: Size<Pixels>, grid: tui::Size) -> (Size<Pixels>, f32) {
    let across = (room.width - MARGIN * 2.) / (cell.width * grid.columns as f32);
    let down = (room.height - MARGIN * 2.) / (cell.height * grid.rows as f32);
    let scale = across.min(down).clamp(0.05, 1.);
    let height = (cell.height * scale).floor().max(px(1.));
    (size(cell.width * scale, height), scale)
}

/// Where the grid begins: in the middle, and at the top.
fn start_of(room: Bounds<Pixels>, cell: Size<Pixels>, grid: tui::Size) -> Point<Pixels> {
    let free = room.size.width - cell.width * grid.columns as f32;
    room.origin + point((free / 2.).floor().max(MARGIN), MARGIN)
}

/// The ground of a terminal app, with an edge around it.
fn paint_stage(
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    grid: tui::Size,
    (ground, edge): (Hsla, Hsla),
    window: &mut Window,
) {
    let area = size(cell.width * grid.columns as f32, cell.height * grid.rows as f32);
    let around = Bounds::new(origin, area).dilate(px(6.));
    window.paint_quad(quad(around, px(4.), ground, px(1.), edge, BorderStyle::Solid));
}

/// The cells that are different from another screen.
fn paint_marks(
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    grid: tui::Size,
    marks: &[(usize, Range<usize>)],
    mark: Hsla,
    window: &mut Window,
) {
    // The other screen may be larger.
    let seen = marks.iter().filter(|(line, _)| *line < grid.rows);
    for (line, columns) in seen.map(|(line, all)| (line, all.start.min(grid.columns)..all.end.min(grid.columns))) {
        let corner = point(cell.width * columns.start as f32, cell.height * *line as f32);
        let area = size(cell.width * columns.len() as f32, cell.height);
        let place = Bounds::new(origin + corner, area);
        window.paint_quad(fill(place, mark.opacity(0.22)));
        let below = Bounds::new(
            place.origin + point(px(0.), cell.height - px(2.)),
            size(area.width, px(2.)),
        );
        window.paint_quad(fill(below, mark));
    }
}

/// A stretch of a line whose characters are all equally wide.
#[derive(Clone)]
struct Piece {
    line: usize,
    column: usize,
    /// How many cells each character takes.
    cells: usize,
    text: String,
    runs: Vec<TextRun>,
}

#[derive(Clone, Copy, PartialEq)]
struct Grid {
    columns: usize,
    lines: usize,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

fn window_size(grid: Grid, cell: Size<Pixels>) -> WindowSize {
    WindowSize {
        num_lines: grid.lines as u16,
        num_cols: grid.columns as u16,
        cell_width: f32::from(cell.width) as u16,
        cell_height: f32::from(cell.height) as u16,
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    /// Without one it only shows what it is fed with.
    sender: Option<Sender>,
    stage: Option<Stage>,
    far: Option<Far>,
    parser: Processor,
    grid: Grid,
    /// What there is room for. Another window may show the same shell in another size.
    wanted: Grid,
    cell: Size<Pixels>,
    origin: Point<Pixels>,
    /// Part of a line the wheel has moved but the grid has not.
    scrolled: Pixels,
    pub exited: bool,
    /// A selection is being drawn with the mouse.
    selecting: bool,
    /// The program was told about a button that is still down.
    held_down: bool,
    /// The cell of the last report to a program that follows the mouse.
    reported: Option<Cell>,
    /// Text of several lines that waits for a prompt which takes it without running it.
    waiting: Option<String>,
    /// A command for a shell that has just started. Typed too early it would show twice.
    held: Option<String>,
    focus: FocusHandle,
    _events: Task<()>,
    pub dir: PathBuf,
    /// The agent of the session it belongs to.
    pub agent: Option<String>,
    model: Entity<Model>,
    to_chat: ToChat,
    /// A command is being written. Dropping the task stops the agent.
    thinking: Option<Task<()>>,
    /// When it was last on screen or typed into.
    pub used: Instant,
    /// Something was typed since the last Enter.
    touched: bool,
    /// What an input method has not finished yet, shown at the cursor.
    marked: String,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.tell(Msg::Shutdown);
    }
}

/// A running shell that has no view yet.
struct Shell {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    events: UnboundedReceiver<Event>,
}

const START_GRID: Grid = Grid {
    columns: 80,
    lines: 24,
};

impl Shell {
    /// `own` is the shell from the settings, or empty for the one of the person.
    fn start(dir: &Path, own: &str) -> std::io::Result<Self> {
        let (sender, events) = unbounded_channel();
        let proxy = Proxy(sender);
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let far = debil_core::host::terminal(dir);
        let (here, wanted) = (far.is_none(), program(own));
        let options = tty::Options {
            working_directory: here.then(|| dir.into()),
            env: env.into(),
            shell: far
                .or_else(|| wanted.clone())
                .map(|(program, args)| tty::Shell::new(program, args)),
            ..tty::Options::default()
        };
        let pty = tty::new(&options, window_size(START_GRID, size(px(8.), px(18.))), 0);
        let pty = pty.map_err(|error| match wanted {
            Some((program, _)) if here && error.kind() == std::io::ErrorKind::NotFound => {
                let text = format!(
                    "“{program}” was not found. Another shell can be chosen in Settings, “Editor and terminal”."
                );
                std::io::Error::other(text)
            }
            _ => error,
        })?;
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &START_GRID,
            proxy.clone(),
        )));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok(Self {
            term,
            sender,
            events,
        })
    }
}

fn passing(sender: EventLoopSender) -> Sender {
    Rc::new(move |message| {
        let _ = sender.send(message);
    })
}

/// Takes what is typed to a server, in the right order.
fn far_sender(
    to: impl Fn(server::App) -> Ask + 'static,
    model: &Entity<Model>,
    cx: &mut Context<Terminal>,
) -> (Sender, Task<()>) {
    let (sender, mut messages) = unbounded_channel::<server::App>();
    let model = model.clone();
    let task = cx.spawn(async move |_, cx| {
        let mut next = None;
        while let Some(mut one) = match next.take() {
            Some(one) => Some(one),
            None => messages.recv().await,
        } {
            // A long text comes in one piece.
            while let server::App::Input(Bytes(all)) = &mut one
                && let Ok(more) = messages.try_recv()
            {
                match more {
                    server::App::Input(Bytes(more)) => all.extend(more),
                    other => {
                        next = Some(other);
                        break;
                    }
                }
            }
            model.read_with(cx, |model, _| model.tell(to(one)));
        }
    });
    let sender = Rc::new(move |message| {
        let _ = match message {
            Msg::Input(bytes) => sender.send(server::App::Input(Bytes(bytes.into_owned()))),
            Msg::Resize(size) => sender.send(server::App::Resize(tui::Size {
                columns: size.num_cols.into(),
                rows: size.num_lines.into(),
            })),
            Msg::Shutdown => Ok(()),
        };
    });
    (sender, task)
}

/// Ligatures would join characters that belong to cells of their own.
fn mono(theme: &Theme) -> Font {
    let mut mono = font(theme.mono_font_family.clone());
    mono.features = FontFeatures::disable_ligatures();
    mono
}

fn cell_of(family: SharedString, font_size: Pixels, height: Pixels, window: &Window) -> Size<Pixels> {
    let system = window.text_system();
    let width = system.ch_advance(system.resolve_font(&font(family)), font_size);
    size(width.unwrap_or(px(8.)), height)
}

impl Stage {
    /// Chosen cells for the message, with what they look like.
    fn quote(&self, text: &str, colours: &str) -> String {
        let Self { look, .. } = self;
        let ground = if look.light { "light" } else { "dark" };
        let mut quoted = format!(
            "From the screen of the terminal app `{}`, {}, {ground} background:\n```\n{text}\n```\n",
            look.command, look.size
        );
        if !colours.is_empty() {
            quoted += &format!("Its colours:\n{colours}");
        }
        if let Some(end) = &look.end {
            quoted += &format!("The program is over: {end}.\n");
        }
        quoted
    }
}

/// Program and arguments. A path with spaces does not need quotes.
fn program(text: &str) -> Option<(String, Vec<String>)> {
    let text = text.trim();
    if Path::new(text).is_file() {
        return Some((text.into(), vec![]));
    }
    let mut words = shlex::split(text)?.into_iter();
    Some((words.next()?, words.collect()))
}

impl Terminal {
    /// The shell of a folder, on the computer where that is. It has the `name` of a session or of
    /// the folder.
    pub fn open(
        name: String,
        dir: PathBuf,
        agent: Option<String>,
        model: Entity<Model>,
        to_chat: ToChat,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        if server_of(&dir).is_some() {
            return Ok(cx.new(|cx| Self::far(name, dir, agent, model, to_chat, cx)));
        }
        let shell = Shell::start(&dir, &model.read(cx).settings.shell)?;
        Ok(cx.new(|cx| Self::new(shell, dir, agent, model, to_chat, cx)))
    }

    fn new(
        shell: Shell,
        dir: PathBuf,
        agent: Option<String>,
        model: Entity<Model>,
        to_chat: ToChat,
        cx: &mut Context<Self>,
    ) -> Self {
        let Shell {
            term,
            sender,
            events,
        } = shell;
        let task = Self::follow(events, cx);
        Self::with(term, Some(passing(sender)), task, (dir, agent), model, to_chat, cx)
    }

    /// A shell on a server, which goes on without this view and without the app. One that has
    /// this name already is shown again.
    fn far(
        name: String,
        dir: PathBuf,
        agent: Option<String>,
        model: Entity<Model>,
        to_chat: ToChat,
        cx: &mut Context<Self>,
    ) -> Self {
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &START_GRID,
            Proxy(unbounded_channel().0),
        )));
        let (folder, own) = (dir.clone(), name.clone());
        let to = move |what| Ask::Shell(folder.clone(), own.clone(), what);
        let (sender, sending) = far_sender(to, &model, cx);
        let mut drawn = model.read(cx).shells.watch_screens();
        let task = cx.spawn(async move |this, cx| {
            // It ends together with this one.
            let _sending = sending;
            while drawn.changed().await.is_ok() {
                if this.update(cx, |this: &mut Self, cx| this.follow_far(cx)).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(8))
                    .await;
            }
        });
        let mut this = Self::with(term, Some(sender), task, (dir, agent), model, to_chat, cx);
        this.far = Some(Far { name, begun: false });
        this.begin_far(cx);
        this
    }

    fn begin_far(&mut self, cx: &mut Context<Self>) {
        let Some(far) = &mut self.far else { return };
        far.begun = false;
        self.exited = false;
        let what = server::App::Start {
            command: String::new(),
            size: tui::Size { columns: self.wanted.columns, rows: self.wanted.lines },
            light: !cx.theme().is_dark(),
        };
        let ask = Ask::Shell(self.dir.clone(), far.name.clone(), what);
        let started = self.model.read(cx).ask(ask, cx);
        cx.spawn(async move |this, cx| {
            let started = started.await;
            let _ = this.update(cx, |this, cx| {
                match started {
                    Ok(_) => {
                        if let Some(far) = &mut this.far {
                            far.begun = true;
                        }
                        // One that was there has another size, and this one may have changed.
                        this.tell(Msg::Resize(window_size(this.wanted, this.cell)));
                        this.follow_far(cx);
                    }
                    Err(error) => {
                        this.exited = true;
                        let text = format!("The terminal could not start: {error}");
                        this.model.update(cx, |model, cx| model.message(Level::Error, text, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows what the shell on a server has drawn.
    fn follow_far(&mut self, cx: &mut Context<Self>) {
        let Some(far) = self.far.as_ref().filter(|far| far.begun) else { return };
        let shells = self.model.read(cx).shells.clone();
        let Some((look, screen)) = shells.look(&far.name).zip(shells.screen(&far.name)) else {
            // Somebody has closed it in another window.
            self.exited = true;
            return cx.notify();
        };
        if !Arc::ptr_eq(&screen, &self.term) {
            self.term = screen;
            (self.reported, self.selecting, self.held_down) = (None, false, false);
        }
        {
            // Another window may have given it another size.
            let term = self.term.lock();
            self.grid = Grid { columns: term.columns(), lines: term.screen_lines() };
        }
        if let Some(text) = shells.copied(&far.name) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.exited = look.end.is_some();
        self.events(vec![], cx);
    }

    /// The person does not want it any more. Without this a shell on a server goes on.
    pub fn close(&self, cx: &App) {
        if let Some(far) = &self.far {
            let ask = Ask::Shell(self.dir.clone(), far.name.clone(), server::App::Close);
            self.model.read(cx).tell(ask);
        }
    }

    /// The screen of a terminal app, which goes on without this view.
    pub fn app(
        session: String,
        look: tui::Look,
        term: tui::Screen,
        dir: PathBuf,
        model: Entity<Model>,
        to_chat: ToChat,
        cx: &mut Context<Self>,
    ) -> Self {
        let to = move |what| Ask::To(session.clone(), Do::App(what));
        let (sender, task) = far_sender(to, &model, cx);
        // The size of an app does not follow the window.
        let sender: Sender = Rc::new(move |message| {
            if matches!(message, Msg::Input(_)) {
                sender(message);
            }
        });
        let mut this = Self::with(term, Some(sender), task, (dir, None), model, to_chat, cx);
        this.grid = Grid { columns: look.size.columns, lines: look.size.rows };
        this.stage = Some(Stage {
            theme: crate::theme::with_light(look.light, cx),
            look,
            room: tui::Size::default(),
            kept: None,
            hint: Hint::Waits,
        });
        this
    }

    /// How the app stands now.
    pub fn set_look(&mut self, look: tui::Look, cx: &mut Context<Self>) {
        if let Some(stage) = &mut self.stage {
            stage.theme = crate::theme::with_light(look.light, cx);
            self.grid = Grid { columns: look.size.columns, lines: look.size.rows };
            if look.end.is_some() && stage.hint == Hint::Shown {
                stage.hint = Hint::Told;
            }
            stage.look = look;
        }
        cx.notify();
    }

    /// Another run of the app, which can be compared with the same screen.
    pub fn go_on(&mut self, look: tui::Look, term: tui::Screen, cx: &mut Context<Self>) {
        self.term = term;
        (self.reported, self.selecting, self.held_down) = (None, false, false);
        self.set_look(look, cx);
    }

    pub fn room(&self) -> Option<tui::Size> {
        self.stage.as_ref().map(|stage| stage.room)
    }

    /// Remembers the screen to compare with, or forgets it.
    pub fn compare(&mut self, on: bool, cx: &mut Context<Self>) {
        // `pieces` locks the screen as well.
        let shot = screen::shot(&*self.term.lock());
        let kept = self.stage.as_ref().filter(|_| on).map(|stage| Kept {
            size: stage.look.size,
            shot,
            pieces: self.pieces(false, &mono(cx.theme()), &stage.theme),
            ground: stage.theme.background,
            light: stage.look.light,
        });
        if let Some(stage) = &mut self.stage {
            stage.kept = kept;
        }
        cx.notify();
    }

    /// Where the screen differs from the remembered one. `None` if there is none.
    pub fn differences(&self) -> Option<Vec<(usize, Range<usize>)>> {
        let kept = self.stage.as_ref()?.kept.as_ref()?;
        Some(screen::differences(&kept.shot, &screen::shot(&*self.term.lock())))
    }

    /// The remembered screen.
    pub fn kept(&self, cx: &App) -> Option<AnyElement> {
        let kept = self.stage.as_ref()?.kept.as_ref()?;
        let (pieces, grid, ground) = (kept.pieces.clone(), kept.size, kept.ground);
        let marks = self.differences().unwrap_or_default();
        let (p, mark) = (crate::theme::palette(cx), crate::theme::palette_on(kept.light).orange);
        let theme = cx.theme();
        let (family, font_size) = (theme.mono_font_family.clone(), theme.mono_font_size);
        let line_height = (font_size * 1.4).round();
        let drawing = canvas(
            move |bounds, window, _| shrunk(bounds.size, cell_of(family, font_size, line_height, window), grid),
            move |bounds, (cell, scale), window, cx| {
                let origin = start_of(bounds, cell, grid);
                paint_stage(origin, cell, grid, (ground, p.line), window);
                for piece in pieces {
                    piece.paint(origin, cell, font_size * scale, window, cx);
                }
                paint_marks(origin, cell, grid, &marks, mark, window);
            },
        );
        let drawing = drawing.size_full();
        Some(div().size_full().overflow_hidden().bg(p.page).child(drawing).into_any_element())
    }

    /// Shows output that comes from somewhere else than a shell, colours included.
    pub fn still(dir: PathBuf, model: Entity<Model>, to_chat: ToChat, cx: &mut Context<Self>) -> Self {
        // Nobody listens: such output must not reach the clipboard or answer a question.
        let proxy = Proxy(unbounded_channel().0);
        let term = Term::new(Config::default(), &START_GRID, proxy);
        let term = Arc::new(FairMutex::new(term));
        let mut this = Self::with(term, None, Task::ready(()), (dir, None), model, to_chat, cx);
        this.clear();
        this
    }

    /// More text for one without a shell.
    pub fn feed(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        self.parser.advance(&mut *self.term.lock(), text.as_bytes());
    }

    pub fn clear(&mut self) {
        // Everything is as at the beginning, and nothing is typed here, so no cursor.
        self.parser = Processor::new();
        self.feed("\x1bc\x1b[3J\x1b[?25l");
    }

    fn with(
        term: Arc<FairMutex<Term<Proxy>>>,
        sender: Option<Sender>,
        task: Task<()>,
        (dir, agent): (PathBuf, Option<String>),
        model: Entity<Model>,
        to_chat: ToChat,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            term,
            sender,
            stage: None,
            far: None,
            parser: Processor::new(),
            grid: START_GRID,
            wanted: START_GRID,
            cell: size(px(8.), px(18.)),
            origin: Point::default(),
            scrolled: px(0.),
            exited: false,
            selecting: false,
            held_down: false,
            reported: None,
            waiting: None,
            held: None,
            dir,
            agent,
            model,
            to_chat,
            thinking: None,
            used: Instant::now(),
            touched: false,
            marked: String::new(),
            focus: cx.focus_handle(),
            _events: task,
        }
    }

    fn follow(mut received: UnboundedReceiver<Event>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(first) = received.recv().await {
                let mut batch = vec![first];
                while let Ok(event) = received.try_recv() {
                    batch.push(event);
                }
                if this.update(cx, |this, cx| this.events(batch, cx)).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(8))
                    .await;
            }
        })
    }

    /// A new shell in the place of the one that has ended.
    fn start_again(&mut self, cx: &mut Context<Self>) {
        if self.far.is_some() {
            self.touched = false;
            (self.waiting, self.held) = (None, None);
            self.begin_far(cx);
            return cx.notify();
        }
        let own = self.model.read(cx).settings.shell.clone();
        match Shell::start(&self.dir, &own) {
            Ok(shell) => {
                self.term = shell.term;
                self.sender = Some(passing(shell.sender));
                self._events = Self::follow(shell.events, cx);
                (self.grid, self.wanted) = (START_GRID, START_GRID);
                (self.exited, self.touched) = (false, false);
                (self.waiting, self.held, self.reported, self.held_down) = (None, None, None, false);
            }
            Err(error) => {
                let text = format!("The shell did not start: {error}");
                self.model
                    .update(cx, |model, cx| model.message(Level::Error, text, cx));
            }
        }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn events(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        for event in events {
            match event {
                Event::PtyWrite(text) => self.send(text.into_bytes()),
                Event::ClipboardStore(_, text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                Event::Exit | Event::ChildExit(_) => self.exited = true,
                Event::ColorRequest(index, answer) => {
                    let set = self.term.lock().colors()[index];
                    let color = set.unwrap_or_else(|| plain_color(index, cx.theme()));
                    self.send(answer(color).into_bytes());
                }
                Event::TextAreaSizeRequest(answer) => {
                    self.send(answer(window_size(self.grid, self.cell)).into_bytes())
                }
                // Letting programs read the clipboard would hand them whatever was copied last.
                _ => {}
            }
        }
        if self.takes_lines()
            && let Some(command) = self.held.take()
        {
            self.enter(&command);
        }
        if self.waiting.is_some() && self.takes_lines() {
            let text = self.waiting.take().unwrap_or_default();
            self.type_text(&text);
        }
        cx.notify();
    }

    /// Whether the prompt takes several lines without running them.
    fn takes_lines(&self) -> bool {
        self.term.lock().mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Puts text at the prompt without running any of it.
    pub fn put(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.replace("\r\n", "\n");
        let kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
        let text: String = text.trim_end().chars().filter(kept).collect();
        if !text.contains('\n') || self.takes_lines() {
            return self.type_text(&text);
        }
        // A shell that has just started says a little later that it can do this.
        self.waiting = Some(match self.waiting.take() {
            Some(before) => format!("{before}\n{text}"),
            None => text,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                let Some(text) = this.waiting.take() else {
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.model.update(cx, |model, cx| {
                    let text = "This shell would run the lines right away, so they are in the clipboard instead.";
                    model.message(Level::Warning, text, cx)
                });
            });
        })
        .detach();
    }

    fn tell(&self, message: Msg) {
        if let Some(sender) = &self.sender {
            sender(message);
        }
    }

    fn send(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            self.tell(Msg::Input(bytes));
        }
    }

    /// Input from the person: jumps back to the prompt and drops the selection.
    fn typed(&self, bytes: Vec<u8>) {
        if self.is_over() {
            return;
        }
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.send(bytes);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.type_text(&text);
            cx.notify();
        }
    }

    /// Text that arrives as a whole, not key by key.
    pub fn type_text(&mut self, text: &str) {
        self.touched = true;
        if self.takes_lines() {
            // An end marker inside the text would let the rest run as typed commands.
            let text = text.replace('\x1b', "");
            self.typed(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        } else {
            self.typed(text.replace("\r\n", "\r").replace('\n', "\r").into_bytes());
        }
    }

    /// Runs a command as if it was typed, once the shell is ready.
    pub fn run(&mut self, command: &str, cx: &mut Context<Self>) {
        if self.takes_lines() {
            return self.enter(command);
        }
        if let Some(before) = self.held.replace(command.to_owned()) {
            self.enter(&before);
        }
        // Not every shell says that it is ready.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY).await;
            let _ = this.update(cx, |this, _| {
                if let Some(command) = this.held.take() {
                    this.enter(&command);
                }
            });
        })
        .detach();
    }

    fn enter(&mut self, command: &str) {
        self.typed(format!("{}\r", command.replace('\n', "\r")).into_bytes());
    }

    fn selected(&self) -> Option<String> {
        let text = self.term.lock().selection_to_string()?;
        (!text.trim().is_empty()).then_some(text)
    }

    /// The end of what the terminal shows and showed, for `@terminal`.
    pub fn recent(&self) -> String {
        let term = self.term.lock();
        let first = term.topmost_line().max(term.bottommost_line() - RECENT);
        let end = Cell::new(term.bottommost_line(), term.last_column());
        let text = term.bounds_to_string(Cell::new(first, Column(0)), end);
        text.trim_end().to_owned()
    }

    /// The line at the cursor, unless a program has the whole screen.
    fn entered(&self) -> Option<String> {
        let term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let at = term.grid().cursor.point;
        let cell = &term.grid()[at];
        // What a shell suggests behind the cursor was not entered.
        let faint = matches!(
            cell.fg,
            Color::Named(NamedColor::BrightBlack) | Color::Indexed(8)
        ) || cell.flags.contains(Flags::DIM);
        let end = match faint {
            true => at.sub(&*term, Boundary::Grid, 1),
            false => term.line_search_right(at),
        };
        let start = term.line_search_left(at);
        (start <= end).then(|| term.bounds_to_string(start, end))
    }

    /// Without a selection the key clears the screen, as shells have it.
    fn add_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.selected() else {
            return self.typed(b"\x0c".to_vec());
        };
        let mut term = self.term.lock();
        let chosen = term.selection.take().and_then(|s| s.to_range(&*term));
        let colours = match (&self.stage, chosen) {
            (Some(_), Some(range)) => screen::colours(&*term, |cell| range.contains(cell)),
            _ => String::new(),
        };
        drop(term);
        self.quote(text.trim_end(), &colours, window, cx);
    }

    /// Somebody tries to select text in a program that takes the mouse.
    pub fn needs_shift(&self) -> bool {
        self.stage.as_ref().is_some_and(|stage| stage.hint == Hint::Shown)
    }

    pub fn has_selection(&self) -> bool {
        self.selected().is_some()
    }

    /// What is selected, or the whole screen of a terminal app as it is now.
    pub fn screen_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_selection() {
            return self.add_to_chat(window, cx);
        }
        let (text, colours) = {
            let term = self.term.lock();
            (screen::text(&*term), screen::colours(&*term, |_| true))
        };
        self.quote(text.trim_end(), &colours, window, cx);
    }

    fn quote(&self, text: &str, colours: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &self.stage {
            Some(stage) => stage.quote(text, colours),
            None => format!("From the terminal:\n```\n{text}\n```\n"),
        };
        let to_chat = self.to_chat.clone();
        window.defer(cx, move |window, cx| to_chat(text, window, cx));
        cx.notify();
    }

    /// Puts a command that does what was described at the prompt, without running it.
    fn command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exited || self.thinking.is_some() || self.sender.is_none() || self.stage.is_some() {
            return;
        }
        let view = cx.weak_entity();
        prompt_text(
            "Write a command",
            "Describe what it should do",
            "Go",
            String::new(),
            window,
            cx,
            move |wish, window, cx| {
                let prompt = assist::shell_command(&wish, std::env::consts::OS);
                let _ = view.update(cx, |this, cx| {
                    this.focus.focus(window, cx);
                    cx.notify();
                    let answer = this.model.update(cx, |model, cx| {
                        model.assist(&this.dir, this.agent.as_deref(), prompt, cx)
                    });
                    let task = cx.spawn(async move |this, cx| {
                        let answer = answer.await;
                        let _ = this.update(cx, |this, cx| {
                            this.thinking = None;
                            match answer.map(|text| assist::one_line(&text)) {
                                Ok(command) => this.put(&command, cx),
                                Err(error) => this.model.update(cx, |model, cx| {
                                    model.message(Level::Warning, error, cx)
                                }),
                            }
                            cx.notify();
                        });
                    });
                    this.thinking = Some(task);
                });
            },
        );
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn fit(&mut self, bounds: Bounds<Pixels>, cell: Size<Pixels>, cx: &mut Context<Self>) {
        self.origin = bounds.origin + point(PADDING, PADDING);
        let edge = if self.stage.is_some() { MARGIN } else { PADDING };
        let columns = ((bounds.size.width - edge * 2.) / cell.width)
            .floor()
            .max(2.) as usize;
        let lines = ((bounds.size.height - edge * 2.) / cell.height)
            .floor()
            .max(1.) as usize;
        if let Some(stage) = &mut self.stage {
            let usual = shrunk(bounds.size, cell, stage.look.size).0;
            stage.room = tui::Size { columns: columns.min(400), rows: lines.min(200) };
            let look = stage.look.size;
            self.grid = Grid { columns: look.columns, lines: look.rows };
            self.cell = usual;
            self.origin = start_of(bounds, usual, look);
            return;
        }
        let grid = Grid { columns, lines };
        if grid != self.wanted || cell != self.cell {
            (self.grid, self.wanted, self.cell) = (grid, grid, cell);
            self.term.lock().resize(grid);
            self.tell(Msg::Resize(window_size(grid, cell)));
            cx.notify();
        }
    }

    /// Line and column of the cursor on the screen.
    fn cursor(&self) -> (usize, usize) {
        let term = self.term.lock();
        let at = term.grid().cursor.point;
        let line = at.line.0 + term.grid().display_offset() as i32;
        (line.max(0) as usize, at.column.0)
    }

    fn cell_at(&self, position: Point<Pixels>) -> (Cell, Side) {
        let x = ((position.x - self.origin.x) / self.cell.width).max(0.);
        let y = ((position.y - self.origin.y) / self.cell.height).max(0.) as usize;
        let offset = self.term.lock().grid().display_offset();
        let cell = Cell::new(
            y.min(self.grid.lines - 1),
            Column((x as usize).min(self.grid.columns - 1)),
        );
        (
            viewport_to_point(offset, cell),
            if x.fract() < 0.5 {
                Side::Left
            } else {
                Side::Right
            },
        )
    }

    /// Whether the program wants the mouse. Shift keeps it for selecting.
    fn follows_mouse(&self, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        !modifiers.shift
            && self.reaches(position)
            && self.term.lock().mode().intersects(TermMode::MOUSE_MODE)
    }

    /// Around the screen of an app there is nothing it could know of, and after its end nobody is there.
    fn reaches(&self, position: Point<Pixels>) -> bool {
        let area = size(
            self.cell.width * self.grid.columns as f32,
            self.cell.height * self.grid.lines as f32,
        );
        let over = self.stage.is_none() || self.held_down || Bounds::new(self.origin, area).contains(&position);
        over && !self.is_over()
    }

    /// The app has ended. Its screen stays to be read.
    fn is_over(&self) -> bool {
        self.stage.as_ref().is_some_and(|stage| stage.look.end.is_some())
    }

    pub fn has_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Tells the program about a button or the wheel.
    fn report(&self, button: u8, down: bool, position: Point<Pixels>, modifiers: Modifiers) {
        let (cell, _) = self.cell_at(position);
        let (offset, mode) = {
            let term = self.term.lock();
            (term.grid().display_offset() as i32, *term.mode())
        };
        let (x, y) = (cell.column.0, (cell.line.0 + offset).max(0) as usize);
        let keys = 8 * u8::from(modifiers.alt) + 16 * u8::from(modifiers.control);
        self.send(mouse_bytes(
            button + keys,
            down,
            x,
            y,
            mode.contains(TermMode::SGR_MOUSE),
        ));
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.hint(Hint::Shown, Hint::Told, cx);
        if self.follows_mouse(event.position, event.modifiers) {
            if let Some(button) = button_code(event.button) {
                self.report(button, true, event.position, event.modifiers);
                self.held_down = true;
            }
            // The program has a use for the right button of its own.
            cx.stop_propagation();
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let (cell, side) = self.cell_at(event.position);
        let kind = match event.click_count {
            1 if event.modifiers.alt => SelectionType::Block,
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.selecting = true;
        self.term.lock().selection = Some(Selection::new(kind, cell, side));
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent) {
        self.reported = None;
        if !std::mem::take(&mut self.selecting)
            && self.held_down
            && self.follows_mouse(event.position, event.modifiers)
            && let Some(button) = button_code(event.button)
        {
            self.report(button, false, event.position, event.modifiers);
        }
        self.held_down = false;
    }

    fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (cell, side) = self.cell_at(event.position);
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            if let Some(selection) = &mut self.term.lock().selection {
                selection.update(cell, side);
            }
            return cx.notify();
        }
        self.selecting = false;
        let mode = *self.term.lock().mode();
        let held = event.pressed_button.and_then(button_code);
        if held == Some(0) && self.held_down && !event.modifiers.shift {
            self.hint(Hint::Waits, Hint::Shown, cx);
        }
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (held.is_some() && mode.contains(TermMode::MOUSE_DRAG));
        if wanted && self.follows_mouse(event.position, event.modifiers) && self.reported != Some(cell) {
            self.reported = Some(cell);
            // 3 stands for no button, 32 for a movement.
            self.report(
                held.unwrap_or(3) + 32,
                true,
                event.position,
                event.modifiers,
            );
        }
    }

    fn hint(&mut self, from: Hint, to: Hint, cx: &mut Context<Self>) {
        if let Some(stage) = self.stage.as_mut().filter(|stage| stage.hint == from) {
            stage.hint = to;
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.scrolled += event.delta.pixel_delta(self.cell.height).y;
        let lines = (self.scrolled / self.cell.height).trunc();
        self.scrolled -= self.cell.height * lines;
        if lines == 0. {
            return;
        }
        let follows = self.follows_mouse(event.position, event.modifiers);
        let mut term = self.term.lock();
        let mode = *term.mode();
        let count = lines.abs() as usize;
        if follows {
            drop(term);
            let button = if lines > 0. { 64 } else { 65 };
            for _ in 0..count {
                self.report(button, true, event.position, event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            // Pagers and editors have no scrollback here; they expect arrow keys.
            drop(term);
            let key = match (lines > 0., mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            if mode.contains(TermMode::ALTERNATE_SCROLL) && self.reaches(event.position) {
                self.send(key.repeat(count).into_bytes());
            }
        } else {
            term.scroll_display(Scroll::Delta(lines as i32));
        }
        cx.notify();
    }

    fn pieces(&self, focused: bool, base: &Font, theme: &Theme) -> Vec<Piece> {
        let term = self.term.lock();
        let content = term.renderable_content();
        let mut pieces: Vec<Piece> = Vec::new();
        let cursor = content.cursor;
        let set = content.colors;
        for cell in content.display_iter {
            let line = cell.point.line.0 + content.display_offset as i32;
            let Some(line) = usize::try_from(line).ok().filter(|l| *l < self.grid.lines) else {
                continue;
            };
            let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
            if cell.flags.intersects(spacers) {
                continue;
            }
            let own = |c: Color, ground: bool| {
                match c {
                    Color::Named(name) => set[name].map(from_rgb),
                    Color::Indexed(index) => set[index as usize].map(from_rgb),
                    Color::Spec(_) => None,
                }
                .or_else(|| color(c, ground, theme))
            };
            let page = matches!(cell.bg, Color::Named(NamedColor::Background));
            let (mut fg, mut bg) = (own(cell.fg, !page), own(cell.bg, true));
            if cell.flags.contains(Flags::INVERSE) {
                (fg, bg) = (
                    Some(bg.unwrap_or(theme.background)),
                    Some(fg.unwrap_or(theme.foreground)),
                );
            }
            if content.selection.is_some_and(|s| s.contains(cell.point)) {
                bg = Some(theme.selection);
            }
            if cell.point == cursor.point && !self.is_over() && cursor.shape != CursorShape::Hidden {
                if focused {
                    (fg, bg) = (Some(theme.background), Some(theme.foreground));
                } else {
                    bg = Some(theme.muted);
                }
            }
            let mut color = fg.unwrap_or(theme.foreground);
            if cell.flags.contains(Flags::DIM) {
                color.a *= 0.6;
            }
            let mut font = base.clone();
            if cell.flags.contains(Flags::BOLD) {
                font.weight = FontWeight::BOLD;
            }
            if cell.flags.contains(Flags::ITALIC) {
                font.style = FontStyle::Italic;
            }
            let underlined = cell.flags.intersects(Flags::ALL_UNDERLINES);
            let struck = cell.flags.contains(Flags::STRIKEOUT);
            let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c.is_control();
            let mut text = String::from(if hidden { ' ' } else { cell.c });
            text.extend(cell.zerowidth().into_iter().flatten());
            let run = TextRun {
                len: text.len(),
                font,
                color,
                background_color: bg,
                underline: underlined.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: struck.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            };
            let cells = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let column = cell.point.column.0;
            // Marks that sit on another character would shift what comes after them.
            let marked = cell.zerowidth().is_some_and(|z| !z.is_empty());
            let last = pieces.last_mut().filter(|p| {
                p.line == line && p.cells == cells && cells == 1 && !marked && !p.ends_marked()
            });
            match last {
                Some(piece) => {
                    piece.text.push_str(&text);
                    let same = |a: &TextRun| {
                        a.font == run.font
                            && a.color == run.color
                            && a.background_color == run.background_color
                            && a.underline == run.underline
                            && a.strikethrough == run.strikethrough
                    };
                    match piece.runs.last_mut().filter(|a| same(a)) {
                        Some(last) => last.len += run.len,
                        None => piece.runs.push(run),
                    }
                }
                None => pieces.push(Piece {
                    line,
                    column,
                    cells,
                    text,
                    runs: vec![run],
                }),
            }
        }
        pieces
    }
}

impl Piece {
    /// Whether it is a single character with marks on it.
    fn ends_marked(&self) -> bool {
        self.runs.len() == 1
            && self.text.chars().count() > 1
            && self.text.chars().nth(1).is_some_and(is_mark)
    }

    fn paint(
        self,
        origin: Point<Pixels>,
        cell: Size<Pixels>,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let at = |cells: usize| cell.width * (self.column + cells) as f32;
        let top = origin.y + cell.height * self.line as f32;
        let (mut byte, mut column) = (0, 0);
        for run in &self.runs {
            let end = byte + run.len;
            let marks = |c: &char| !is_mark(*c);
            let count = self.text[byte..end].chars().filter(marks).count() * self.cells;
            if let Some(color) = run.background_color {
                let corner = point(origin.x + at(column), top);
                let area = size(at(column + count) - at(column), cell.height);
                window.paint_quad(fill(Bounds::new(corner, area), color));
            }
            (byte, column) = (end, column + count);
        }
        let blank = self.text.chars().all(|c| c == ' ');
        if blank && self.runs.iter().all(|r| r.underline.is_none()) {
            return;
        }
        let mut runs = self.runs;
        for run in &mut runs {
            run.background_color = None;
        }
        let width = cell.width * self.cells as f32;
        let corner = point(origin.x + cell.width * self.column as f32, top);
        let system = window.text_system().clone();
        let line = system.shape_line(self.text.into(), font_size, &runs, Some(width));
        if let Err(error) = line.paint(corner, cell.height, TextAlign::Left, None, window, cx) {
            log::debug!("terminal line: {error:#}");
        }
    }
}

/// Characters that take no cell of their own.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}')
}

fn button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

fn from_rgb(c: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into()
}

/// What a program learns when it asks for a color nobody has changed.
fn plain_color(index: usize, theme: &Theme) -> Rgb {
    let shown = match u8::try_from(index) {
        Ok(index) => color(Color::Indexed(index), false, theme),
        Err(_) if index == NamedColor::Background as usize => Some(theme.background),
        Err(_) => None,
    };
    let c = Rgba::from(shown.unwrap_or(theme.foreground));
    let part = |value: f32| (value * 255.).round() as u8;
    Rgb {
        r: part(c.r),
        g: part(c.g),
        b: part(c.b),
    }
}

/// `None` is the terminal's own foreground or background. `ground` asks for the color behind
/// the text, or for text on such a color.
fn color(color: Color, ground: bool, theme: &Theme) -> Option<Hsla> {
    let ansi = |index: u8| match index {
        // White text has to be dark on a light page, but white behind text or on a color has to stay light.
        7 if ground && !theme.is_dark() => rgb(0xd4d4d4).into(),
        15 if ground && !theme.is_dark() => rgb(0xf2f2f2).into(),
        0 => rgb(0x3b3b3b).into(),
        1 => theme.red,
        2 => theme.green,
        3 => theme.yellow,
        4 => theme.blue,
        5 => theme.magenta,
        6 => theme.cyan,
        7 => theme.foreground.opacity(0.8),
        8 => theme.muted_foreground,
        9 => theme.red_light,
        10 => theme.green_light,
        11 => theme.yellow_light,
        12 => theme.blue_light,
        13 => theme.magenta_light,
        14 => theme.cyan_light,
        _ => theme.foreground,
    };
    let from = |r: u8, g: u8, b: u8| Hsla::from(rgb(u32::from_be_bytes([0, r, g, b])));
    match color {
        Color::Named(NamedColor::Foreground | NamedColor::Background | NamedColor::Cursor) => None,
        Color::Named(NamedColor::BrightForeground) => Some(theme.foreground),
        Color::Named(NamedColor::DimForeground) => Some(theme.muted_foreground),
        Color::Named(name) => {
            let index = name as usize;
            // The dim variants follow the special colours, in the same order as the first eight.
            Some(if index < 16 {
                ansi(index as u8)
            } else {
                ansi((index - NamedColor::DimBlack as usize) as u8).opacity(0.7)
            })
        }
        Color::Spec(c) => Some(from(c.r, c.g, c.b)),
        Color::Indexed(index @ 0..16) => Some(ansi(index)),
        Color::Indexed(index @ 16..232) => {
            let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
            let n = index - 16;
            Some(from(level(n / 36), level(n / 6 % 6), level(n % 6)))
        }
        Color::Indexed(index) => {
            let level = 8 + (index - 232) * 10;
            Some(from(level, level, level))
        }
    }
}

/// What a terminal sends for a key. `None` leaves the key to the app.
fn key_bytes(key: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    let held = Held {
        shift: m.shift,
        alt: m.alt,
        control: m.control,
    };
    let bytes = tui::keys::key_bytes(&key.key, key.key_char.as_deref(), held, app_cursor);
    bytes.filter(|_| !m.platform)
}

/// Text from the keyboard or an input method. There is nothing to read back from a terminal.
impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.touched = true;
        self.typed(text.as_bytes().to_vec());
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.replace('\n', " ");
        cx.notify();
    }

    /// Where the list of an input method opens.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, column) = self.cursor();
        let place = point(
            self.cell.width * column as f32,
            self.cell.height * line as f32,
        );
        Some(Bounds::new(self.origin + place, self.cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.stage.as_ref().map_or(cx.theme(), |stage| &stage.theme);
        let (family, font_size) = (cx.theme().mono_font_family.clone(), cx.theme().mono_font_size);
        let line_height = (font_size * 1.4).round();
        let mono = mono(cx.theme());
        let ground = theme.background;
        let staged = self.stage.as_ref().map(|stage| stage.look.size);
        let marks = self.differences().unwrap_or_default();
        let p = crate::theme::palette(cx);
        let mark = self.stage.as_ref().map_or(p.orange, |stage| crate::theme::palette_on(stage.look.light).orange);
        let pieces = self.pieces(self.focus.is_focused(window), &mono, theme);
        self.used = Instant::now();
        let marked = (!self.marked.is_empty()).then(|| {
            let run = TextRun {
                len: self.marked.len(),
                font: mono.clone(),
                color: theme.foreground,
                background_color: Some(theme.muted),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    ..UnderlineStyle::default()
                }),
                strikethrough: None,
            };
            (SharedString::from(self.marked.clone()), run)
        });
        let (line, column) = self.cursor();
        let (input, focus) = (cx.entity(), self.focus.clone());
        let view = cx.weak_entity();
        let family_for_size = family.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                let cell = cell_of(family_for_size, font_size, line_height, window);
                let _ = view.update(cx, |this, cx| this.fit(bounds, cell, cx));
                match staged {
                    Some(grid) => shrunk(bounds.size, cell, grid),
                    None => (cell, 1.),
                }
            },
            move |bounds, (cell, scale), window, cx| {
                let origin = match staged {
                    Some(grid) => start_of(bounds, cell, grid),
                    None => bounds.origin + point(PADDING, PADDING),
                };
                let font_size = font_size * scale;
                if let Some(grid) = staged {
                    paint_stage(origin, cell, grid, (ground, p.line), window);
                }
                for piece in pieces {
                    piece.paint(origin, cell, font_size, window, cx);
                }
                if let Some(grid) = staged {
                    paint_marks(origin, cell, grid, &marks, mark, window);
                }
                if let Some((text, run)) = marked {
                    let place = point(cell.width * column as f32, cell.height * line as f32);
                    let system = window.text_system().clone();
                    let text = system.shape_line(text, font_size, &[run], None);
                    let (at, height) = (origin + place, cell.height);
                    let _ = text.paint_background(at, height, TextAlign::Left, None, window, cx);
                    let _ = text.paint(at, height, TextAlign::Left, None, window, cx);
                }
                window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
            },
        );
        // A terminal app has a button for this below its screen.
        let selected = self.stage.is_none() && self.has_selection();
        let buttons = h_flex()
            .absolute()
            .top(px(4.))
            .right(px(8.))
            .rounded(px(6.))
            .font_family(cx.theme().font_family.clone())
            .text_sm()
            // Clicks here must not start a selection below.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(selected, |this| {
                this.bg(p.card).border_1().border_color(p.line).child(
                    quiet("terminal-to-chat", cx)
                        .xsmall()
                        .icon(IconName::MessageSquarePlus)
                        .label("Add to message")
                        .tooltip_with_action(
                            "Add the selected text to the message",
                            &AddToChat,
                            None,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.add_to_chat(window, cx))),
                )
            })
            .child(if self.thinking.is_some() {
                h_flex()
                    .gap_1()
                    .child(busy(px(12.), crate::theme::palette(cx).soft))
                    .child(
                        quiet("terminal-cancel", cx)
                            .xsmall()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.thinking = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            } else if self.sender.is_none() || self.stage.is_some() {
                div().into_any_element()
            } else {
                // Only under the pointer, because it covers the end of a line.
                div()
                    .opacity(0.)
                    .group_hover("terminal", |style| style.opacity(1.))
                    .child(
                        quiet("terminal-command", cx)
                            .xsmall()
                            .icon(IconName::Sparkles)
                            .tooltip_with_action("Describe a command", &InlineCommand, None)
                            .on_click(cx.listener(|this, _, window, cx| this.command(window, cx))),
                    )
                    .into_any_element()
            });
        let (view, menu_of) = (cx.weak_entity(), cx.weak_entity());
        let released = move |event: &MouseUpEvent, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, _| this.release(event));
        };
        let terminal = div()
            .id("terminal")
            .group("terminal")
            .role(Role::Terminal)
            .aria_label("Terminal")
            .key_context(if self.stage.is_some() { "Terminal TerminalApp" } else { "Terminal" })
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(if staged.is_some() { p.page } else { ground })
            .font_family(family)
            .text_size(font_size)
            .line_height(line_height)
            .cursor_text()
            .on_action(cx.listener(|this, _: &PasteText, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &AddToChat, window, cx| this.add_to_chat(window, cx)))
            .on_action(cx.listener(|this, _: &InlineCommand, window, cx| this.command(window, cx)))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| this.copy(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.sender.is_none() {
                    return;
                }
                this.hint(Hint::Shown, Hint::Told, cx);
                if this.exited && event.keystroke.key == "enter" {
                    this.start_again(cx);
                    return cx.stop_propagation();
                }
                // Plain characters come as text, also those an input method makes of several keys.
                let keys = event.keystroke.modifiers;
                if event.keystroke.key_char.is_some() && keys.is_subset_of(&Modifiers::shift()) {
                    let printed = |text: &String| !text.contains(char::is_control);
                    if event.keystroke.key_char.as_ref().is_some_and(printed) {
                        return;
                    }
                }
                let app_cursor = this.term.lock().mode().contains(TermMode::APP_CURSOR);
                if let Some(bytes) = key_bytes(&event.keystroke, app_cursor) {
                    match event.keystroke.key.as_str() {
                        "enter" if std::mem::take(&mut this.touched) && this.stage.is_none() => {
                            if let Some(line) = this.entered() {
                                let dir = this.dir.clone();
                                this.model
                                    .update(cx, |model, _| model.did(Doing::ran(&dir, &line)));
                            }
                        }
                        "enter" => {}
                        _ => this.touched = true,
                    }
                    this.typed(bytes);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_any_mouse_down(cx.listener(|this, event, window, cx| this.press(event, window, cx)))
            .on_mouse_up(MouseButton::Left, released.clone())
            .on_mouse_up(MouseButton::Middle, released.clone())
            .on_mouse_up(MouseButton::Right, released.clone())
            .on_mouse_up_out(MouseButton::Left, released.clone())
            .on_mouse_up_out(MouseButton::Middle, released.clone())
            .on_mouse_up_out(MouseButton::Right, released)
            .on_mouse_move(cx.listener(|this, event, _, cx| this.drag(event, cx)))
            .on_scroll(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .child(measure.absolute().size_full())
            .when(self.exited, |this| {
                let p = cx.theme();
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w_full()
                        .p(PADDING)
                        .bg(p.background)
                        .border_t_1()
                        .border_color(p.border)
                        .font_family(p.font_family.clone())
                        .text_color(p.muted_foreground)
                        .child(
                            h_flex().gap_2().child("The shell has ended.").child(
                                Button::new("new-shell")
                                    .small()
                                    .outline()
                                    .label("Start a new one")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_again(cx);
                                        this.focus(window, cx);
                                    })),
                            ),
                        ),
                )
            })
            .child(buttons);
        // The menu takes the letters of what it is on.
        div()
            .id("terminal-place")
            .size_full()
            .font_family(cx.theme().font_family.clone())
            .child(terminal)
            .context_menu(move |menu, _, cx| {
                let Some(this) = menu_of.upgrade().map(|view| view.read(cx)) else {
                    return menu;
                };
                let (chosen, still) = (this.selected().is_some(), this.sender.is_none());
                let app = this.stage.is_some();
                menu.menu_with_disabled("Copy", Box::new(CopyText), !chosen)
                    .menu_with_disabled("Paste", Box::new(PasteText), still)
                    .separator()
                    .menu_with_disabled("Add to the message", Box::new(AddToChat), !chosen)
                    .menu_with_disabled("Describe a command…", Box::new(InlineCommand), still || app)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(key: &'static str) -> Vec<u8> {
        key_bytes(&Keystroke::parse(key).unwrap(), false).unwrap()
    }

    #[::core::prelude::v1::test]
    fn keys_become_terminal_input() {
        assert_eq!(bytes("ctrl-c"), b"\x03");
        assert_eq!(bytes("ctrl-w"), b"\x17");
        assert_eq!(bytes("up"), b"\x1b[A");
        assert_eq!(bytes("ctrl-right"), b"\x1b[1;5C");
        assert_eq!(bytes("shift-tab"), b"\x1b[Z");
        assert_eq!(bytes("alt-b"), b"\x1bb");
        assert_eq!(
            key_bytes(&Keystroke::parse("up").unwrap(), true).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(key_bytes(&Keystroke::parse("cmd-k").unwrap(), false), None);
    }

    #[::core::prelude::v1::test]
    fn an_app_is_in_the_middle_and_never_past_the_edge() {
        let (cell, grid) = (size(px(8.), px(16.)), tui::Size { columns: 80, rows: 24 });
        let room = |width| Bounds::new(point(px(100.), px(50.)), size(px(width), px(500.)));
        assert_eq!(start_of(room(1000.), cell, grid), point(px(280.), px(64.)));
        let narrow = room(300.);
        let (cell, scale) = shrunk(narrow.size, cell, grid);
        assert!(scale < 0.5);
        assert_eq!(start_of(narrow, cell, grid), point(px(114.), px(64.)));
        assert_eq!(start_of(room(20.), cell, grid).x, px(114.));
    }

    #[::core::prelude::v1::test]
    fn a_shell_may_have_arguments() {
        let words = |text| program(text).map(|(name, args)| (name, args.join("|")));
        assert_eq!(words(""), None);
        assert_eq!(words("fish"), Some(("fish".into(), "".into())));
        let with = Some(("/bin/bash".into(), "-l|-c|a b".into()));
        assert_eq!(words("/bin/bash -l -c 'a b'"), with);
    }

    #[::core::prelude::v1::test]
    fn the_mouse_is_reported_in_both_forms() {
        assert_eq!(mouse_bytes(0, true, 4, 9, true), b"\x1b[<0;5;10M");
        assert_eq!(mouse_bytes(0, false, 4, 9, true), b"\x1b[<0;5;10m");
        assert_eq!(mouse_bytes(2, false, 0, 0, false), b"\x1b[M#!!");
        assert!(mouse_bytes(0, true, 300, 0, false).is_empty());
    }
}
