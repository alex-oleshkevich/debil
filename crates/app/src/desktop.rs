//! Mouse, keyboard and screen of this computer, for agents the person lets use them.

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use debil_core::computer::Desktop;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard as _, Mouse as _};
use serde_json::Value;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use xcap::image::{DynamicImage, ImageFormat, imageops::FilterType};
use xcap::{Monitor, Window};

/// Longest side of a picture. Models see no more than this, and it costs less.
const SIDE: u32 = 1280;
/// How long a program gets to show what an action did.
const SETTLE: Duration = Duration::from_millis(600);
const NO_INPUT: &str = "This desktop does not let other programs use mouse and keyboard. That works on X11, and on \
    Wayland with compositors like Sway, Hyprland and labwc, but not with GNOME or KDE yet.";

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
    input: Option<Enigo>,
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

/// The hands of the agent during one action.
struct Hands<'a> {
    input: &'a mut Enigo,
    stop: &'a AtomicBool,
    person: &'a Person,
    /// Where the pointer was left.
    at: Option<(i32, i32)>,
}

impl Hands<'_> {
    fn mark(&mut self) {
        self.at = self.input.location().ok().filter(|_| !is_wayland());
    }

    /// Ends the action if somebody wants that.
    fn check(&mut self) -> Result<()> {
        let now = self.input.location().ok();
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
}

/// The part of the desktop one screen shows, and how large its picture was.
struct View {
    monitor: Monitor,
    picture: (u32, u32),
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
}

fn connect() -> Result<Enigo> {
    // It would send everything to both, and the second time through XWayland.
    let nowhere = || Some("debil-nowhere".to_owned());
    let wayland = is_wayland();
    let settings = enigo::Settings {
        x11_display: if wayland { nowhere() } else { None },
        wayland_display: if wayland { None } else { nowhere() },
        ..enigo::Settings::default()
    };
    Enigo::new(&settings).map_err(|error| anyhow!("{NO_INPUT} ({error})"))
}

fn failed(error: enigo::InputError) -> anyhow::Error {
    log::warn!("mouse and keyboard: {error}");
    anyhow!("{NO_INPUT} ({error})")
}

impl Screen {
    /// The receiver has to be answered by whoever knows the window.
    pub fn new() -> (Self, UnboundedReceiver<Question>) {
        let (ask, questions) = unbounded_channel();
        let screen = Self {
            state: Mutex::default(),
            typing_in: Mutex::default(),
            person: Arc::default(),
            ask,
        };
        (screen, questions)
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
        let moved = hands.input.move_mouse(at.0, at.1, Coordinate::Abs);
        moved.map_err(failed)?;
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
                    let click = hands.input.button(button, Direction::Click);
                    click.map_err(failed)?;
                    sleep(Duration::from_millis(40));
                }
            }
            "drag" => {
                let (from, to) = (place(hands, "x", "y")?, place(hands, "to_x", "to_y")?);
                // Nothing may be dropped on what it may not click either.
                self.go_outside(hands, to)?;
                self.go_outside(hands, from)?;
                let down = hands.input.button(button, Direction::Press);
                down.map_err(failed)?;
                let moved = (1..=10).try_for_each(|step| {
                    let part = |a: i32, b: i32| a + (b - a) * step / 10;
                    let at = (part(from.0, to.0), part(from.1, to.1));
                    sleep(Duration::from_millis(15));
                    hands.check()?;
                    let moved = hands.input.move_mouse(at.0, at.1, Coordinate::Abs);
                    hands.mark();
                    moved.map_err(failed)
                });
                sleep(Duration::from_millis(80));
                // Whatever happened, the button must not stay down.
                let up = hands.input.button(button, Direction::Release);
                moved.and(up.map_err(failed))?;
            }
            "scroll" => {
                if args["x"].is_null() {
                    self.need_outside()?;
                } else {
                    let at = place(hands, "x", "y")?;
                    self.go_outside(hands, at)?;
                }
                let down = args["down"].as_i64().unwrap_or(5).clamp(-50, 50) as i32;
                let scrolled = hands.input.scroll(down, Axis::Vertical);
                scrolled.map_err(failed)?;
            }
            "type" => {
                let text = text("text").context("type needs a text")?;
                self.need_other_window()?;
                hands.mark();
                // In pieces, so that it ends when somebody wants that.
                let letters: Vec<char> = text.chars().collect();
                for piece in letters.chunks(12) {
                    hands.check()?;
                    let piece = String::from_iter(piece);
                    hands.input.text(&piece).map_err(failed)?;
                }
            }
            "press" => {
                let (held, key) = keys(text("key").context("press needs a key")?)?;
                self.need_other_window()?;
                hands.check()?;
                self.person.own.store(key == Key::Escape, Relaxed);
                let input = &mut *hands.input;
                let mut down = Vec::new();
                let mut result = Ok(());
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
                result.map_err(failed)?;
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
        if action == "list" {
            return Ok((list()?, None));
        }
        let view = View::new(args["screen"].as_u64().unwrap_or(1) as usize)?;
        let done = match action {
            "screenshot" => String::new(),
            "wait" => {
                let seconds = args["seconds"].as_f64().unwrap_or(2.);
                let end = Instant::now() + Duration::from_secs_f64(seconds.clamp(0., 10.));
                while Instant::now() < end && !stop.load(Relaxed) {
                    sleep(Duration::from_millis(50));
                }
                "Waited. ".into()
            }
            _ => {
                let mut state = self.state();
                let mut input = match state.input.take() {
                    Some(input) => input,
                    None => connect()?,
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
                    false => state.left = input.location().ok(),
                }
                state.input = Some(input);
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
        let now = input.as_ref().and_then(|input| input.location().ok());
        let moved = match (*left, now) {
            (Some(left), Some(now)) => is_far(left, now),
            _ => false,
        };
        *left = now;
        interfered || moved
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
        Ok(Self { monitor, picture })
    }

    fn capture(&self) -> Result<String> {
        let image = self
            .monitor
            .capture_image()
            .context("the screen cannot be seen")?;
        let (width, height) = self.picture;
        let image = DynamicImage::ImageRgba8(image);
        let image = image.resize_exact(width, height, FilterType::Triangle);
        let mut png = Cursor::new(Vec::new());
        image.into_rgb8().write_to(&mut png, ImageFormat::Png)?;
        let data = STANDARD.encode(png.into_inner());
        Ok(format!("data:image/png;base64,{data}"))
    }

    /// From a place in the picture to one the mouse understands.
    fn place(&self, x: f64, y: f64, input: &Enigo) -> Result<(i32, i32)> {
        let (width, height) = self.picture;
        ensure!(
            (0. ..=f64::from(width)).contains(&x) && (0. ..=f64::from(height)).contains(&y),
            "{x}, {y} is outside the picture, which is {width} × {height}"
        );
        let monitor = &self.monitor;
        let x = f64::from(monitor.x()?) + x / f64::from(width) * f64::from(monitor.width()?);
        let y = f64::from(monitor.y()?) + y / f64::from(height) * f64::from(monitor.height()?);
        if !is_wayland() {
            return Ok((x.round() as i32, y.round() as i32));
        }
        // Here a place is a part of all screens together, given in the size of the first one.
        let (mut right, mut bottom) = (1., 1.);
        for monitor in Monitor::all()? {
            right = f64::max(right, f64::from(monitor.x()?) + f64::from(monitor.width()?));
            bottom = f64::max(
                bottom,
                f64::from(monitor.y()?) + f64::from(monitor.height()?),
            );
        }
        let first = input.main_display().map_err(failed)?;
        let part = |at: f64, all: f64, first: i32| (at / all * f64::from(first)).round() as i32;
        Ok((part(x, right, first.0), part(y, bottom, first.1)))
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
