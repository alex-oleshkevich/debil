//! Mouse and keyboard through the desktop itself, as GNOME and KDE want it on Wayland. The
//! desktop asks the person once and gives a token, with which it does not ask again.

use anyhow::{Context as _, Result};
use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use ashpd::desktop::screencast::{Screencast, SelectSourcesOptions, SourceType, Stream};
use ashpd::desktop::{PersistMode, Session};
use futures_lite::future;
use std::path::Path;
use std::time::Duration;

/// How long the person has to answer the desktop.
const ANSWER: Duration = Duration::from_secs(120);

pub struct Portal {
    desktop: RemoteDesktop,
    session: Session<RemoteDesktop>,
    /// One for each screen that was allowed.
    screens: Vec<(Stream, Place)>,
    /// Where the pointer was sent last.
    at: Option<(i32, i32)>,
    /// The desktop took the permission back, or ended.
    pub is_over: bool,
}

/// Whether this is a desktop that lets nobody in by another way.
pub fn is_needed() -> bool {
    let name = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let name = name.to_lowercase();
    ["gnome", "kde", "unity", "pantheon"]
        .iter()
        .any(|desktop| name.split(':').any(|part| part == *desktop))
}

impl Drop for Portal {
    fn drop(&mut self) {
        async_io::block_on(future::or(
            async {
                let _ = self.session.close().await;
            },
            async {
                async_io::Timer::after(Duration::from_secs(1)).await;
            },
        ));
    }
}

impl Portal {
    /// Asks the desktop. `token` is a file with what it gave for the last yes.
    pub fn connect(token: &Path) -> Result<Self> {
        let known = std::fs::read_to_string(token).ok();
        // Each token works once.
        let _ = std::fs::remove_file(token);
        let (portal, new) = async_io::block_on(future::or(Self::ask(known), async {
            async_io::Timer::after(ANSWER).await;
            anyhow::bail!("Nobody answered the question of the desktop about remote control.")
        }))?;
        if let Some(new) = new
            && let Err(error) = keep(token, &new)
        {
            log::warn!("the desktop will ask again: {error:#}");
        }
        Ok(portal)
    }

    async fn ask(token: Option<String>) -> Result<(Self, Option<String>)> {
        let missing = "This desktop has no portal for remote control. Install xdg-desktop-portal \
            and the part of it for your desktop.";
        let desktop = RemoteDesktop::new().await.context(missing)?;
        let cast = Screencast::new().await.context(missing)?;
        let session = desktop.create_session(Default::default()).await.context(missing)?;
        let devices = SelectDevicesOptions::default()
            .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(token.as_deref());
        desktop.select_devices(&session, devices).await?.response()?;
        // Places are only known on screens that are part of it.
        let screens = SelectSourcesOptions::default()
            .set_multiple(true)
            .set_sources(SourceType::MONITOR);
        cast.select_sources(&session, screens).await?.response()?;
        let answer = desktop.start(&session, None, Default::default()).await?;
        let answer = answer
            .response()
            .context("The user did not allow remote control in the question of the desktop.")?;
        // GNOME has a switch for that in its question, which is off at first.
        if !answer.devices().contains(DeviceType::KEYBOARD | DeviceType::POINTER) {
            let _ = session.close().await;
            anyhow::bail!(
                "The user shared the screen but did not allow remote control. Ask them to switch on \
                 “Allow Remote Interaction” in the question of the desktop, then try again."
            );
        }
        let streams = answer.streams().to_vec();
        let said: Vec<_> = streams.iter().map(|s| (s.position(), s.size())).collect();
        let places = places(&said).context("The desktop does not say how large the screens are.")?;
        let portal = Self {
            screens: streams.into_iter().zip(places).collect(),
            desktop,
            session,
            at: None,
            is_over: false,
        };
        Ok((portal, answer.restore_token().map(String::from)))
    }

    pub fn location(&self) -> Option<(i32, i32)> {
        self.at
    }

    /// Where a part of a screen is, such as its middle for a half and a half. The desktop may
    /// list the screens in another order, so the corner decides if there is one like it.
    pub fn spot(
        &self,
        corner: (i32, i32),
        number: usize,
        all: usize,
        part: (f64, f64),
    ) -> Result<(i32, i32)> {
        let same = |(stream, _): &&(Stream, Place)| stream.position() == Some(corner);
        let screen = self.screens.iter().find(same);
        // The place in the list only says something if all of them were allowed.
        let screen = screen.or(self.screens.get(number).filter(|_| self.screens.len() == all));
        let screen = screen.context("That screen was not allowed in the question of the desktop.")?;
        let (x, y, width, height) = screen.1;
        let along = |start: i32, side: i32, part: f64| {
            start + ((f64::from(side) * part) as i32).clamp(0, (side - 1).max(0))
        };
        Ok((along(x, width, part.0), along(y, height, part.1)))
    }

    /// Goes to a place of all screens together, in their own units.
    pub fn go(&mut self, x: i32, y: i32) -> Result<()> {
        let (screen, x_there, y_there) =
            on_screen(&self.screens.iter().map(|(_, place)| *place).collect::<Vec<_>>(), x, y)
                .context("That screen was not allowed in the question of the desktop.")?;
        let node = self.screens[screen].0.pipe_wire_node_id();
        let options = Default::default();
        let (session, desktop) = (&self.session, &self.desktop);
        let work = desktop.notify_pointer_motion_absolute(session, node, x_there, y_there, options);
        let done = async_io::block_on(work);
        self.said(done)?;
        self.at = Some((x, y));
        Ok(())
    }

    fn said(&mut self, done: ashpd::Result<()>) -> Result<()> {
        self.is_over |= done.is_err();
        done.context("The desktop ended the remote control. The next step asks for it again.")
    }

    /// 0 is the left button, 1 the right one and 2 the one in the middle.
    pub fn button(&mut self, number: i32, down: bool) -> Result<()> {
        const LEFT: i32 = 0x110;
        let work = self.desktop.notify_pointer_button(
            &self.session,
            LEFT + number,
            state(down),
            Default::default(),
        );
        let done = async_io::block_on(work);
        self.said(done)
    }

    pub fn scroll(&mut self, down: i32) -> Result<()> {
        let options = Default::default();
        let work = self.desktop.notify_pointer_axis_discrete(
            &self.session,
            Axis::Vertical,
            down,
            options,
        );
        let done = async_io::block_on(work);
        self.said(done)
    }

    pub fn key(&mut self, symbol: u32, down: bool) -> Result<()> {
        let work = self.desktop.notify_keyboard_keysym(
            &self.session,
            symbol as i32,
            state(down),
            Default::default(),
        );
        let done = async_io::block_on(work);
        self.said(done)
    }

    pub fn text(&mut self, text: &str) -> Result<()> {
        for letter in text.chars() {
            let symbol = symbol(letter);
            self.key(symbol, true)?;
            self.key(symbol, false)?;
        }
        Ok(())
    }
}

fn state(down: bool) -> KeyState {
    match down {
        true => KeyState::Pressed,
        false => KeyState::Released,
    }
}

type Place = (i32, i32, i32, i32);

type Pair = Option<(i32, i32)>;

/// From the corner and the size of each screen. Those without a corner stand side by side, so that
/// no two are at the same place.
fn places(said: &[(Pair, Pair)]) -> Option<Vec<Place>> {
    let known = said.iter().all(|(corner, _)| corner.is_some());
    let mut right = 0;
    said.iter()
        .map(|(corner, size)| {
            let (width, height) = (*size)?;
            let (x, y) = corner.filter(|_| known).unwrap_or((right, 0));
            right += width;
            Some((x, y, width, height))
        })
        .collect()
}

/// The screen that has a place, and where on it that is.
fn on_screen(screens: &[Place], x: i32, y: i32) -> Option<(usize, f64, f64)> {
    let fits = |&(left, top, width, height): &Place| {
        (0..width).contains(&(x - left)) && (0..height).contains(&(y - top))
    };
    let screen = screens.iter().position(fits)?;
    let (left, top, ..) = screens[screen];
    Some((screen, f64::from(x - left), f64::from(y - top)))
}

/// The number X11 has for a letter, which the portal wants as well.
pub fn symbol(letter: char) -> u32 {
    match (letter, letter as u32) {
        ('\n' | '\r', _) => 0xff0d,
        ('\t', _) => 0xff09,
        (_, code @ (0x20..=0x7e | 0xa0..=0xff)) => code,
        (_, code) => 0x0100_0000 + code,
    }
}

/// Only for this person: whoever has it may use the computer.
fn keep(file: &Path, token: &str) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let _ = std::fs::remove_file(file);
    let mut open = std::fs::OpenOptions::new();
    let mut file = open.write(true).create_new(true).mode(0o600).open(file)?;
    file.write_all(token.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_on_its_screen() {
        let screens = [(0, 0, 1920, 1080), (1920, 200, 1280, 720)];
        assert_eq!(on_screen(&screens, 10, 20), Some((0, 10., 20.)));
        assert_eq!(on_screen(&screens, 2000, 300), Some((1, 80., 100.)));
        assert_eq!(on_screen(&screens, 2000, 100), None);
        assert_eq!(on_screen(&screens, 1920, 300), Some((1, 0., 100.)));
        let size = Some((100, 50));
        let beside = Some(vec![(0, 0, 100, 50), (100, 0, 100, 50)]);
        assert_eq!(places(&[(None, size), (None, size)]), beside);
        assert_eq!(places(&[(Some((0, 0)), size), (Some((100, 0)), size)]), beside);
        assert_eq!(places(&[(None, None)]), None);
    }

    #[test]
    fn letters_have_the_numbers_of_their_keys() {
        assert_eq!((symbol('a'), symbol('é'), symbol('\n')), (0x61, 0xe9, 0xff0d));
        assert_eq!(symbol('я'), 0x0100_044f);
    }

    #[test]
    fn the_token_is_for_nobody_else() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        for token in ["one", "two"] {
            keep(&file, token).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), token);
        }
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
