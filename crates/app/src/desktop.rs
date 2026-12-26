//! Mouse, keyboard and screen of this computer, for agents the person lets use them.

#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod tree;
#[cfg(not(target_os = "linux"))]
#[path = "desktop/no_portal.rs"]
mod portal;
#[cfg(not(target_os = "linux"))]
#[path = "desktop/no_tree.rs"]
mod tree;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use debil_core::computer::Desktop;
use portal::Portal;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard as _, Mouse as _};
use serde_json::Value;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tree::Tree;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use xcap::image::{DynamicImage, ImageFormat, imageops::FilterType};
use xcap::{Monitor, Window};

/// Longest side of a picture. Models see no more than this, and it costs less.
const SIDE: u32 = 1280;
/// How long a program gets to show what an action did.
const SETTLE: Duration = Duration::from_millis(600);
const NO_INPUT: &str = "This desktop does not let other programs use mouse and keyboard. That works on X11, and on \
    Wayland with compositors like Sway, Hyprland and labwc, and with the portal of GNOME and KDE. Use read, and \
    click or type with an element, which need neither.";

/// How long Escape is listened for after an action.
const LISTEN: Duration = Duration::from_secs(60);
const TERMINALS: &[&str] = &[
    "term",
    "konsole",
    "kitty",
    "alacritty",
    "ghostty",
    "foot",
    "tilix",
    "rio",
    "ptyxis",
    "cmd",
    "powershell",
    "warp",
];
/// Programs that ask for a password or decide what others may do.
const PROTECTED: &[&str] = &[
    "polkit",
    "pinentry",
    "gcr-prompter",
    "kwallet",
    "ksecretd",
    "askpass",
    "lxqt-sudo",
    "gksu",
    "securityagent",
    "system settings",
    "systemsettings",
    "task manager",
    "taskmgr",
    "regedit",
    "registry editor",
    // Asks for passwords itself.
    "gnome-shell",
    // Asks whether agents may use the computer.
    "xdg-desktop-portal",
];

/// Where the pointer and the keys go now.
#[derive(Clone, Copy, Default)]
pub struct Ours {
    /// The window of debil is under the pointer.
    pub hovered: bool,
    /// What is typed goes to debil.
    pub active: bool,
}

pub type Question = std::sync::mpsc::Sender<Ours>;

#[derive(Default)]
struct State {
    input: Option<Input>,
    /// Where the last action left the pointer.
    left: Option<(i32, i32)>,
    /// It left the pointer on the window of debil.
    on_us: bool,
}

/// Whether the person wants the computer back.
#[derive(Default)]
struct Person {
    interfered: AtomicBool,
    /// The agent presses Escape itself.
    own: AtomicBool,
    until: Mutex<Option<Instant>>,
}

impl Person {
    /// Notices Escape for a while, whatever program has the keyboard. X11 only.
    fn listen(self: &Arc<Self>) {
        let mut until = self.until.lock().unwrap_or_else(|e| e.into_inner());
        if until.replace(Instant::now() + LISTEN).is_none() && !is_wayland() {
            let person = self.clone();
            std::thread::spawn(move || {
                if let Err(error) = person.wait_for_escape() {
                    log::warn!("Escape cannot be noticed: {error:#}");
                }
            });
        }
    }

    #[cfg(target_os = "linux")]
    fn wait_for_escape(&self) -> Result<()> {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::ConnectionExt as _;
        const ESCAPE: u32 = 0xff1b;
        let (screen, _) = x11rb::connect(None)?;
        let (first, last) = (screen.setup().min_keycode, screen.setup().max_keycode);
        let map = screen.get_keyboard_mapping(first, last - first + 1)?;
        let map = map.reply()?;
        let mut codes = map.keysyms.chunks(map.keysyms_per_keycode.max(1).into());
        let at = codes.position(|names| names.contains(&ESCAPE));
        let code = usize::from(first) + at.context("this keyboard has no Escape")?;
        loop {
            sleep(Duration::from_millis(30));
            let keys = screen.query_keymap()?.reply()?.keys;
            if keys[code / 8] & 1 << (code % 8) != 0 && !self.own.load(Relaxed) {
                self.interfered.store(true, Relaxed);
            }
            let mut until = self.until.lock().unwrap_or_else(|e| e.into_inner());
            if until.is_none_or(|until| until < Instant::now()) {
                *until = None;
                return Ok(());
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn wait_for_escape(&self) -> Result<()> {
        Ok(())
    }
}

/// Whatever this desktop lets move the mouse.
enum Input {
    Direct(Box<Enigo>),
    Portal(Box<Portal>),
}

impl Input {
    fn location(&self) -> Option<(i32, i32)> {
        match self {
            Input::Direct(input) => input.location().ok(),
            Input::Portal(portal) => portal.location(),
        }
    }

    fn go(&mut self, x: i32, y: i32) -> Result<()> {
        match self {
            Input::Direct(input) => input.move_mouse(x, y, Coordinate::Abs).map_err(failed),
            Input::Portal(portal) => portal.go(x, y),
        }
    }

    fn button(&mut self, button: Button, way: Direction) -> Result<()> {
        let portal = match self {
            Input::Direct(input) => return input.button(button, way).map_err(failed),
            Input::Portal(portal) => portal,
        };
        let number = match button {
            Button::Right => 1,
            Button::Middle => 2,
            _ => 0,
        };
        if way != Direction::Release {
            portal.button(number, true)?;
        }
        if way != Direction::Press {
            portal.button(number, false)?;
        }
        Ok(())
    }

    fn scroll(&mut self, down: i32) -> Result<()> {
        match self {
            Input::Direct(input) => input.scroll(down, Axis::Vertical).map_err(failed),
            Input::Portal(portal) => portal.scroll(down),
        }
    }

    fn text(&mut self, text: &str) -> Result<()> {
        match self {
            Input::Direct(input) => input.text(text).map_err(failed),
            Input::Portal(portal) => portal.text(text),
        }
    }

    fn key(&mut self, key: Key, way: Direction) -> Result<()> {
        let portal = match self {
            Input::Direct(input) => return input.key(key, way).map_err(failed),
            Input::Portal(portal) => portal,
        };
        let symbol = symbol(key);
        if way != Direction::Release {
            portal.key(symbol, true)?;
        }
        if way != Direction::Press {
            portal.key(symbol, false)?;
        }
        Ok(())
    }
}

/// The number X11 has for a key.
fn symbol(key: Key) -> u32 {
    match key {
        Key::Unicode(letter) => portal::symbol(letter),
        Key::Control => 0xffe3,
        Key::Shift => 0xffe1,
        Key::Alt => 0xffe9,
        Key::Meta => 0xffeb,
        Key::Return => 0xff0d,
        Key::Tab => 0xff09,
        Key::Escape => 0xff1b,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Space => 0x20,
        Key::LeftArrow => 0xff51,
        Key::UpArrow => 0xff52,
        Key::RightArrow => 0xff53,
        Key::DownArrow => 0xff54,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::F1 => 0xffbe,
        Key::F2 => 0xffbf,
        Key::F3 => 0xffc0,
        Key::F4 => 0xffc1,
        Key::F5 => 0xffc2,
        Key::F6 => 0xffc3,
        Key::F7 => 0xffc4,
        Key::F8 => 0xffc5,
        Key::F9 => 0xffc6,
        Key::F10 => 0xffc7,
        Key::F11 => 0xffc8,
        Key::F12 => 0xffc9,
        // `key_named` gives no others.
        _ => 0,
    }
}

/// The hands of the agent during one action.
struct Hands<'a> {
    input: &'a mut Input,
    stop: &'a AtomicBool,
    person: &'a Person,
    /// Where the pointer was left.
    at: Option<(i32, i32)>,
}

impl Hands<'_> {
    fn mark(&mut self) {
        self.at = self.input.location().filter(|_| !is_wayland());
    }

    /// Ends the action if somebody wants that.
    fn check(&mut self) -> Result<()> {
        let now = self.input.location().filter(|_| !is_wayland());
        if self.at.zip(now).is_some_and(|(at, now)| is_far(at, now)) {
            self.person.interfered.store(true, Relaxed);
        }
        let halt = self.stop.load(Relaxed) || self.person.interfered.load(Relaxed);
        ensure!(!halt, "Stopped before it was done.");
        Ok(())
    }
}

fn is_far(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() > 8
}

fn is_one_of(window: &Window, names: &[&str]) -> bool {
    let program = window.app_name().unwrap_or_default().to_lowercase();
    names.iter().any(|name| program.contains(name))
}

/// The window that gets what is typed. Not every desktop tells.
fn focused() -> Option<Window> {
    let mut windows = Window::all().unwrap_or_default().into_iter();
    windows.find(|w| w.is_focused().unwrap_or(false))
}

fn window_at(at: (i32, i32)) -> Option<Window> {
    let covers = |w: &Window| {
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let (x, y) = (w.x().ok()?, w.y().ok()?);
        let (right, bottom) = (x + size(w.width().ok()?), y + size(w.height().ok()?));
        let shown = !w.is_minimized().unwrap_or(false);
        Some(shown && (x..right).contains(&at.0) && (y..bottom).contains(&at.1))
    };
    let windows = Window::all().unwrap_or_default().into_iter();
    let below = windows.filter(|w| covers(w).unwrap_or(false));
    below.max_by_key(|w| w.z().unwrap_or(0))
}

fn refuse_protected(window: Option<Window>) -> Result<()> {
    let Some(window) = window.filter(|w| is_one_of(w, PROTECTED)) else {
        return Ok(());
    };
    bail!(
        "{} is about passwords or permissions, which only the user decides. Ask them to do it.",
        window.app_name().unwrap_or_default()
    )
}

/// Gives a window the keyboard. Only X11 lets a program do that for others.
#[cfg(target_os = "linux")]
fn activate(window: u32) -> Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};
    let (screen, number) = x11rb::connect(None)?;
    let root = screen.setup().roots[number].root;
    let name = screen.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?;
    // 2 says that the person wants it, as a taskbar does.
    let event = ClientMessageEvent::new(32, window, name.atom, [2, 0, 0, 0, 0]);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    screen.send_event(false, root, mask, event)?.check()?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn activate(_: u32) -> Result<()> {
    bail!("only the user can do that here")
}

pub struct Screen {
    state: Mutex<State>,
    /// The window the agent types into. It loses the keyboard while the person answers a question.
    typing_in: Mutex<Option<u32>>,
    person: Arc<Person>,
    ask: UnboundedSender<Question>,
    /// What other programs tell about their windows, once somebody has asked.
    tree: Mutex<Option<Tree>>,
    /// The only program that agents may use. All if it is empty.
    only: Mutex<String>,
    /// Where the yes to the question of the desktop is kept.
    token: PathBuf,
}

/// The part of the desktop one screen shows, and how large its picture was.
struct View {
    monitor: Monitor,
    /// Counted from 0.
    number: usize,
    picture: (u32, u32),
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
}

fn connect(token: &std::path::Path) -> Result<Input> {
    if is_wayland() && portal::is_needed() {
        return Ok(Input::Portal(Box::new(Portal::connect(token)?)));
    }
    // It would send everything to both, and the second time through XWayland.
    let nowhere = || Some("debil-nowhere".to_owned());
    let wayland = is_wayland();
    let settings = enigo::Settings {
        x11_display: if wayland { nowhere() } else { None },
        wayland_display: if wayland { None } else { nowhere() },
        ..enigo::Settings::default()
    };
    match Enigo::new(&settings) {
        Ok(input) => Ok(Input::Direct(Box::new(input))),
        Err(error) => Err(anyhow!("{NO_INPUT} ({error})")),
    }
}

fn failed(error: enigo::InputError) -> anyhow::Error {
    log::warn!("mouse and keyboard: {error}");
    anyhow!("{NO_INPUT} ({error})")
}

impl Screen {
    /// The receiver has to be answered by whoever knows the window.
    pub fn new(token: PathBuf) -> (Self, UnboundedReceiver<Question>) {
        let (ask, questions) = unbounded_channel();
        let screen = Self {
            state: Mutex::default(),
            typing_in: Mutex::default(),
            person: Arc::default(),
            ask,
            tree: Mutex::default(),
            only: Mutex::default(),
            token,
        };
        (screen, questions)
    }

    /// Lets agents use only one program, or all if the name is empty.
    pub fn limit(&self, program: &str) {
        *self.only.lock().unwrap_or_else(|e| e.into_inner()) = program.trim().to_owned();
        // What was read of the others is of no use any more.
        *self.tree.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn only(&self) -> Option<String> {
        let only = self.only.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Some(only).filter(|only| !only.is_empty())
    }

    /// Does something with what other programs tell about their windows.
    fn with_tree<T>(&self, work: impl FnOnce(&mut Tree) -> Result<T>) -> Result<T> {
        let mut tree = self.tree.lock().unwrap_or_else(|e| e.into_inner());
        let tree = match &mut *tree {
            Some(tree) => tree,
            none => none.insert(Tree::connect()?),
        };
        work(tree)
    }

    /// Names of the programs that tell what is in their windows. May block.
    pub fn programs(&self) -> Result<Vec<String>> {
        let mut names = self.with_tree(|tree| tree.names())?;
        names.retain(|name| !is_protected(name));
        Ok(names)
    }

    fn read(&self, program: Option<&str>) -> Result<String> {
        let only = self.only();
        let exact = only.is_some();
        self.with_tree(|tree| tree.read(only.as_deref().or(program), exact, is_protected))
    }

    /// Uses an element that was read. None if the field has the keyboard now, but the text has
    /// to be typed.
    fn use_element(
        &self,
        action: &str,
        number: u64,
        args: &Value,
        stop: &AtomicBool,
    ) -> Result<Option<String>> {
        let program = self.with_tree(|tree| {
            match action {
                "click" => tree.press(number, stop)?,
                "scroll" => tree.reveal(number, stop)?,
                "type" => {
                    let text = args["text"].as_str().context("type needs a text")?;
                    if !tree.write(number, text, stop)? {
                        return Ok(None);
                    }
                }
                other => bail!("{other} works with x and y, not with an element."),
            }
            Ok(tree.program_of(number).map(String::from))
        })?;
        let Some(program) = program else {
            return Ok(None);
        };
        sleep(SETTLE);
        // Something else may be there now, such as a dialog, or the program has ended.
        let now = self.read(Some(&program));
        Ok(Some(match now {
            Ok(now) => format!("Done. Now there is:\n{now}"),
            Err(error) => format!("Done. {error:#}"),
        }))
    }

    /// What is left of the actions when only one program may be used.
    fn act_in(
        &self,
        only: &str,
        action: &str,
        args: &Value,
        stop: &AtomicBool,
    ) -> Result<(String, Option<String>)> {
        let element = args["element"].as_u64();
        match action {
            "list" => Ok((format!("You may only use {only}. Start with read."), None)),
            "screenshot" => Ok((
                format!("This is the window of {only}. Use its elements, x and y do not work."),
                Some(window_of(only)?),
            )),
            "wait" | "read" => Ok((self.read(None)?, None)),
            "click" | "type" | "scroll" if let Some(number) = element => {
                match self.use_element(action, number, args, stop)? {
                    Some(text) => Ok((text, None)),
                    None => bail!("{only} does not let others write into this field."),
                }
            }
            _ => bail!(
                "You may only use {only}, and only through what read lists: click, type and \
                 scroll with an `element`. Mouse and keyboard would reach other programs too."
            ),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An agent must not press the buttons that let it do more.
    fn ours(&self) -> Result<Ours> {
        let (answer, ours) = std::sync::mpsc::channel();
        self.ask.send(answer).ok().context("the window is closed")?;
        ours.recv_timeout(Duration::from_secs(3))
            .context("the window does not answer")
    }

    fn go(&self, hands: &mut Hands, at: (i32, i32)) -> Result<()> {
        hands.check()?;
        hands.input.go(at.0, at.1)?;
        hands.mark();
        // The programs hear about it a little later.
        sleep(Duration::from_millis(80));
        hands.check()
    }

    fn go_outside(&self, hands: &mut Hands, at: (i32, i32)) -> Result<()> {
        self.go(hands, at)?;
        self.need_outside()?;
        refuse_protected(window_at(at).filter(|_| !is_wayland()))
    }

    fn need_outside(&self) -> Result<()> {
        ensure!(
            !self.ours()?.hovered,
            "That is the window of debil, which you may not use. Move or cover it, or ask the user to."
        );
        Ok(())
    }

    fn do_it(&self, hands: &mut Hands, view: &View, args: &Value) -> Result<String> {
        let place = |hands: &Hands, x: &str, y: &str| -> Result<(i32, i32)> {
            let (x, y) = (args[x].as_f64(), args[y].as_f64());
            let (x, y) = x.zip(y).context("this action needs x and y")?;
            view.place(x, y, hands.input)
        };
        let button = match args["button"].as_str() {
            Some("right") => Button::Right,
            Some("middle") => Button::Middle,
            _ => Button::Left,
        };
        let text = |key: &str| args[key].as_str().filter(|t| !t.is_empty());
        match args["action"].as_str().unwrap_or_default() {
            "move" => {
                let at = place(hands, "x", "y")?;
                self.go(hands, at)?;
            }
            "click" => {
                let at = place(hands, "x", "y")?;
                self.go_outside(hands, at)?;
                for _ in 0..args["count"].as_u64().unwrap_or(1).clamp(1, 3) {
                    hands.check()?;
                    hands.input.button(button, Direction::Click)?;
                    sleep(Duration::from_millis(40));
                }
            }
            "drag" => {
                let (from, to) = (place(hands, "x", "y")?, place(hands, "to_x", "to_y")?);
                // Nothing may be dropped on what it may not click either.
                self.go_outside(hands, to)?;
                self.go_outside(hands, from)?;
                hands.input.button(button, Direction::Press)?;
                let moved = (1..=10).try_for_each(|step| {
                    let part = |a: i32, b: i32| a + (b - a) * step / 10;
                    let at = (part(from.0, to.0), part(from.1, to.1));
                    sleep(Duration::from_millis(15));
                    hands.check()?;
                    let moved = hands.input.go(at.0, at.1);
                    hands.mark();
                    moved
                });
                sleep(Duration::from_millis(80));
                // Whatever happened, the button must not stay down.
                let up = hands.input.button(button, Direction::Release);
                moved.and(up)?;
            }
            "scroll" => {
                if args["x"].is_null() {
                    self.need_outside()?;
                } else {
                    let at = place(hands, "x", "y")?;
                    self.go_outside(hands, at)?;
                }
                let down = args["down"].as_i64().unwrap_or(5).clamp(-50, 50) as i32;
                hands.input.scroll(down)?;
            }
            "type" => {
                let text = text("text").context("type needs a text")?;
                let portal = matches!(hands.input, Input::Portal(_));
                ensure!(
                    !portal || text.is_ascii(),
                    "This desktop drops letters that the keyboard layout may not have, so nothing was \
                     typed. Find the field with read and use type with its `element`."
                );
                self.need_other_window()?;
                hands.mark();
                // In pieces, so that it ends when somebody wants that.
                let letters: Vec<char> = text.chars().collect();
                for piece in letters.chunks(12) {
                    hands.check()?;
                    let piece = String::from_iter(piece);
                    hands.input.text(&piece)?;
                }
                if portal {
                    return Ok("Done. Letters are missing if the keyboard layout of the user has no Latin ones.".into());
                }
            }
            "press" => {
                let (held, key) = keys(text("key").context("press needs a key")?)?;
                self.need_other_window()?;
                hands.check()?;
                self.person.own.store(key == Key::Escape, Relaxed);
                let input = &mut *hands.input;
                let mut down = Vec::new();
                let mut result: Result<()> = Ok(());
                for key in held {
                    result = result.and_then(|()| input.key(key, Direction::Press));
                    down.push(key);
                }
                result = result.and_then(|()| input.key(key, Direction::Click));
                for key in down.into_iter().rev() {
                    let up = input.key(key, Direction::Release);
                    result = result.and(up);
                }
                if key == Key::Escape {
                    sleep(Duration::from_millis(100));
                    self.person.own.store(false, Relaxed);
                }
                result?;
            }
            other => bail!("there is no action called {other:?}"),
        }
        Ok("Done.".into())
    }

    /// The window that gets what the agent types, once the person has answered.
    fn typing_in(&self) -> Option<Window> {
        let mut known = self.typing_in.lock().unwrap_or_else(|e| e.into_inner());
        if self.ours().is_ok_and(|ours| !ours.active) {
            let window = focused();
            *known = window.as_ref().and_then(|w| w.id().ok());
            return window;
        }
        let id = (*known)?;
        let mut windows = Window::all().unwrap_or_default().into_iter();
        windows.find(|w| w.id().is_ok_and(|it| it == id))
    }

    fn need_other_window(&self) -> Result<()> {
        if self.ours()?.active
            && !is_wayland()
            && let Some(id) = self.typing_in().and_then(|w| w.id().ok())
        {
            activate(id)?;
            let end = Instant::now() + Duration::from_secs(1);
            while self.ours()?.active && Instant::now() < end {
                sleep(Duration::from_millis(50));
            }
        }
        ensure!(
            !self.ours()?.active,
            "What you type would go to the window of debil, which you may not use. Click the \
             program you mean first. If the user has to answer each time, ask them to allow it for \
             this session."
        );
        refuse_protected(focused())
    }
}

impl Desktop for Screen {
    fn act(&self, args: &Value, stop: &AtomicBool) -> Result<(String, Option<String>)> {
        self.person.listen();
        let action = args["action"].as_str().unwrap_or_default();
        if let Some(only) = self.only() {
            if action == "wait" {
                pause(args, stop);
            }
            return self.act_in(&only, action, args, stop);
        }
        if action == "list" {
            return Ok((list()?, None));
        }
        if action == "read" {
            return Ok((self.read(args["program"].as_str())?, None));
        }
        if let Some(number) = args["element"].as_u64()
            && let Some(text) = self.use_element(action, number, args, stop)?
        {
            return Ok((text, None));
        }
        let view = View::new(args["screen"].as_u64().unwrap_or(1) as usize)?;
        let done = match action {
            "screenshot" => String::new(),
            "wait" => {
                pause(args, stop);
                "Waited. ".into()
            }
            _ => {
                let mut state = self.state();
                let mut input = match state.input.take() {
                    Some(input) => input,
                    None => connect(&self.token)?,
                };
                let mut hands = Hands {
                    input: &mut input,
                    stop,
                    person: &self.person,
                    at: None,
                };
                let done = self.do_it(&mut hands, &view, args);
                match is_wayland() {
                    true => state.on_us = self.ours().is_ok_and(|ours| ours.hovered),
                    false => state.left = input.location(),
                }
                state.input = match (&done, input) {
                    // What failed there may be over for good, and the next step asks again.
                    (Err(_), Input::Portal(portal)) if portal.is_over => None,
                    (_, input) => Some(input),
                };
                drop(state);
                let done = done?;
                sleep(SETTLE);
                self.typing_in();
                format!("{done} ")
            }
        };
        let (width, height) = view.picture;
        let picture = view.capture()?;
        Ok((
            format!("{done}The picture is {width} × {height} pixels."),
            Some(picture),
        ))
    }

    fn typed_command(&self, args: &Value) -> Option<String> {
        if let Some(number) = args["element"].as_u64() {
            let text = args["text"].as_str()?.trim();
            let program = self.with_tree(|tree| Ok(tree.program_of(number).map(String::from)));
            let program = program.ok().flatten()?.to_lowercase();
            let terminal = TERMINALS.iter().any(|name| program.contains(name));
            return (terminal && !text.is_empty()).then(|| text.to_owned());
        }
        // Also for a key, so that it is known where that goes.
        let window = self.typing_in();
        let text = args["text"].as_str()?.trim();
        let terminal = window.is_some_and(|w| is_one_of(&w, TERMINALS));
        (terminal && !text.is_empty()).then(|| text.to_owned())
    }

    fn is_taken_over(&self) -> bool {
        let interfered = self.person.interfered.swap(false, Relaxed);
        let mut state = self.state();
        if is_wayland() {
            // A compositor does not tell where the pointer is, but the window knows if it is here.
            let now = self.ours().is_ok_and(|ours| ours.hovered);
            return interfered | (now && !std::mem::replace(&mut state.on_us, now));
        }
        let State { input, left, .. } = &mut *state;
        let now = input.as_ref().and_then(|input| input.location());
        let moved = match (*left, now) {
            (Some(left), Some(now)) => is_far(left, now),
            _ => false,
        };
        *left = now;
        interfered || moved
    }

    fn limit(&self) -> Option<String> {
        self.only()
    }

    fn let_go(&self) {
        self.state().input = None;
    }

    fn how_to_stop(&self) -> &'static str {
        match is_wayland() {
            true => "Move the mouse to this window to stop it.",
            false => "Press Escape or move the mouse yourself to stop it.",
        }
    }
}

impl View {
    fn new(number: usize) -> Result<Self> {
        let monitors = Monitor::all().context("the screen cannot be seen")?;
        let count = monitors.len();
        let monitor = monitors.into_iter().nth(number.saturating_sub(1));
        let monitor = monitor.with_context(|| format!("there are only {count} screens"))?;
        let picture = shrunk(monitor.width()?, monitor.height()?);
        Ok(Self {
            monitor,
            number: number.saturating_sub(1),
            picture,
        })
    }

    fn capture(&self) -> Result<String> {
        let image = self.monitor.capture_image();
        encoded(image.context("the screen cannot be seen")?, self.picture)
    }

    /// From a place in the picture to one the mouse understands.
    fn place(&self, x: f64, y: f64, input: &Input) -> Result<(i32, i32)> {
        let (width, height) = self.picture;
        ensure!(
            (0. ..=f64::from(width)).contains(&x) && (0. ..=f64::from(height)).contains(&y),
            "{x}, {y} is outside the picture, which is {width} × {height}"
        );
        let monitor = &self.monitor;
        let input = match input {
            Input::Direct(input) => input,
            Input::Portal(portal) => {
                let corner = (monitor.x()?, monitor.y()?);
                let part = (x / f64::from(width), y / f64::from(height));
                return portal.spot(corner, self.number, Monitor::all()?.len(), part);
            }
        };
        let x = f64::from(monitor.x()?) + x / f64::from(width) * f64::from(monitor.width()?);
        let y = f64::from(monitor.y()?) + y / f64::from(height) * f64::from(monitor.height()?);
        if !is_wayland() {
            return Ok((x.round() as i32, y.round() as i32));
        }
        // Here a place is a part of all screens together, given in the size of the first one.
        let (mut across, mut down) = (Vec::new(), Vec::new());
        for monitor in Monitor::all()? {
            let (x, y) = (f64::from(monitor.x()?), f64::from(monitor.y()?));
            across.extend([x, x + f64::from(monitor.width()?)]);
            down.extend([y, y + f64::from(monitor.height()?)]);
        }
        let first = input.main_display().map_err(failed)?;
        Ok((along(x, &across, first.0), along(y, &down, first.1)))
    }
}

/// Where `at` is between the first and the last of `edges`, as a part of `size`. A screen left of
/// the first one begins below zero.
fn along(at: f64, edges: &[f64], size: i32) -> i32 {
    let start = edges.iter().copied().fold(f64::MAX, f64::min);
    let end = edges.iter().copied().fold(f64::MIN, f64::max);
    ((at - start) / (end - start).max(1.) * f64::from(size)).round() as i32
}

fn encoded(image: xcap::image::RgbaImage, (width, height): (u32, u32)) -> Result<String> {
    let image = DynamicImage::ImageRgba8(image);
    let image = image.resize_exact(width, height, FilterType::Triangle);
    let mut png = Cursor::new(Vec::new());
    image.into_rgb8().write_to(&mut png, ImageFormat::Png)?;
    let data = STANDARD.encode(png.into_inner());
    Ok(format!("data:image/png;base64,{data}"))
}

fn is_protected(program: &str) -> bool {
    let program = program.to_lowercase();
    PROTECTED.iter().any(|it| program.contains(it))
}

/// A picture of one program, and of nothing that is beside it.
fn window_of(program: &str) -> Result<String> {
    ensure!(!is_protected(program), "{program} is only for the user.");
    ensure!(
        !is_wayland(),
        "Here a picture would show the whole screen, so there is none. Use read."
    );
    let mut windows = Window::all()?.into_iter();
    let fits = |w: &Window| {
        tree::is_exactly(&w.app_name().unwrap_or_default(), program)
            && !w.is_minimized().unwrap_or(false)
    };
    let window = windows.find(fits);
    let window = window.with_context(|| format!("{program} has no window that can be seen."))?;
    let image = window.capture_image()?;
    let size = shrunk(image.width(), image.height());
    encoded(image, size)
}

fn pause(args: &Value, stop: &AtomicBool) {
    let seconds = args["seconds"].as_f64().unwrap_or(2.);
    let end = Instant::now() + Duration::from_secs_f64(seconds.clamp(0., 10.));
    while Instant::now() < end && !stop.load(Relaxed) {
        sleep(Duration::from_millis(50));
    }
}

fn shrunk(width: u32, height: u32) -> (u32, u32) {
    let scale = (f64::from(SIDE) / f64::from(width.max(height).max(1))).min(1.);
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(width), side(height))
}

fn list() -> Result<String> {
    let mut lines = Vec::new();
    for (n, monitor) in Monitor::all()?.iter().enumerate() {
        let (width, height) = shrunk(monitor.width()?, monitor.height()?);
        lines.push(format!("Screen {}: {width} × {height}", n + 1));
    }
    // Not every desktop tells what is open.
    for window in Window::all().unwrap_or_default() {
        let title = window.title().unwrap_or_default();
        let hidden = window.is_minimized().unwrap_or(false);
        if !title.is_empty() {
            let program = window.app_name().unwrap_or_default();
            let hidden = if hidden { ", minimized" } else { "" };
            lines.push(format!("Window: {title} ({program}{hidden})"));
        }
    }
    Ok(lines.join("\n"))
}

/// `ctrl+shift+t` as the keys to hold and the one to press.
fn keys(text: &str) -> Result<(Vec<Key>, Key)> {
    // `ctrl++` means the plus.
    let (held, key) = match text.strip_suffix('+') {
        Some(rest) if rest.is_empty() || rest.ends_with('+') => (rest.trim_end_matches('+'), "+"),
        _ => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let held = held.split('+').filter(|k| !k.trim().is_empty());
    let held = held.map(key_named).collect::<Result<_>>()?;
    Ok((held, key_named(key)?))
}

fn key_named(name: &str) -> Result<Key> {
    let mut chars = name.chars();
    if let (Some(only), None) = (chars.next(), chars.next()) {
        return Ok(Key::Unicode(only.to_ascii_lowercase()));
    }
    Ok(match name.trim().to_lowercase().as_str() {
        "ctrl" | "control" => Key::Control,
        "shift" => Key::Shift,
        "alt" | "option" => Key::Alt,
        "super" | "meta" | "cmd" | "command" | "win" => Key::Meta,
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "up" | "arrowup" => Key::UpArrow,
        "down" | "arrowdown" => Key::DownArrow,
        "left" | "arrowleft" => Key::LeftArrow,
        "right" | "arrowright" => Key::RightArrow,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => bail!("there is no key called {name:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_people_write_them() {
        assert_eq!(keys("Enter").unwrap(), (vec![], Key::Return));
        let both = vec![Key::Control, Key::Shift];
        assert_eq!(keys("ctrl+shift+T").unwrap(), (both, Key::Unicode('t')));
        assert_eq!(
            keys("ctrl++").unwrap(),
            (vec![Key::Control], Key::Unicode('+'))
        );
        assert_eq!(keys("+").unwrap(), (vec![], Key::Unicode('+')));
        assert!(keys("ctrl+nothing").is_err());
    }

    #[test]
    fn a_picture_is_never_larger_than_the_screen() {
        assert_eq!(shrunk(1024, 768), (1024, 768));
        assert_eq!(shrunk(3840, 2160), (1280, 720));
    }
}
