//! What is in the windows of other programs, as they tell it to screen readers: buttons and
//! fields with their names. An agent presses those by number, without a picture and without the
//! mouse, which stays with the person.

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use atspi::connection::{AccessibilityConnection, set_session_accessibility};
use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt as _};
use atspi::proxy::proxy_ext::ProxyExt as _;
use atspi::{Interface, ObjectRefOwned, Role, ScrollType, State, StateSet};
use futures_lite::future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// More lines than this are of no use to a model.
const LINES: usize = 250;
/// How many things are looked at to find them.
const LOOKS: usize = 4000;
const TIME: Duration = Duration::from_secs(10);
/// Text of a field, and a name.
const LONGEST: usize = 100;

/// Numbers go on after a new connection, so an old one never means something else.
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Something that was read, by its number.
struct Found {
    object: ObjectRefOwned,
    role: Role,
    name: String,
    program: String,
}

pub struct Tree {
    connection: AccessibilityConnection,
    found: Vec<Found>,
    /// The number of the first of them.
    first: usize,
}

/// A program that tells what is in its windows.
struct Program {
    name: String,
    object: ObjectRefOwned,
}

/// Runs something that talks to other programs, which may hang.
fn wait<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    async_io::block_on(future::or(work, async {
        async_io::Timer::after(TIME).await;
        Err(anyhow!("The program did not answer in time."))
    }))
}

impl Tree {
    pub fn connect() -> Result<Self> {
        wait(async {
            // Many programs tell nothing until somebody asks for it.
            if let Err(error) = set_session_accessibility(true).await {
                log::warn!("accessibility was not switched on: {error}");
            }
            let connection = AccessibilityConnection::new().await;
            let connection = connection.context(
                "Programs cannot be read here, as the accessibility service (at-spi2-core) does not run.",
            )?;
            Ok(Self {
                connection,
                found: Vec::new(),
                first: NEXT.load(Ordering::Relaxed),
            })
        })
    }

    async fn at<'a>(&'a self, object: &'a ObjectRefOwned) -> Result<AccessibleProxy<'a>> {
        let bus = self.connection.connection();
        Ok(object.as_accessible_proxy(bus).await?)
    }

    /// All except our own, which an agent may not use.
    async fn programs(&self) -> Result<Vec<Program>> {
        let root = self.connection.root_accessible_on_registry().await?;
        let bus = self.connection.connection();
        let names = atspi::zbus::fdo::DBusProxy::new(bus).await?;
        let mut programs = Vec::new();
        for object in root.get_children().await? {
            let Some(place) = object.name().cloned() else {
                continue;
            };
            let id = names.get_connection_unix_process_id(place.into()).await;
            if id.is_ok_and(|id| id == std::process::id()) {
                continue;
            }
            // One that has just ended is still in the list.
            let Ok(name) = async { anyhow::Ok(self.at(&object).await?.name().await?) }.await
            else {
                continue;
            };
            if !name.is_empty() {
                programs.push(Program { name, object });
            }
        }
        Ok(programs)
    }

    /// The names of the programs that can be read.
    pub fn names(&self) -> Result<Vec<String>> {
        let programs = wait(self.programs())?;
        let mut names: Vec<_> = programs.into_iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// Lists what can be used in the windows of a program, or of the one in front. `refused`
    /// says which programs an agent has to leave alone.
    pub fn read(
        &mut self,
        wanted: Option<&str>,
        exact: bool,
        refused: impl Fn(&str) -> bool,
    ) -> Result<String> {
        // Numbers are not used twice, or one from an older list could mean something else now.
        let first = self.first + self.found.len();
        let (program, text, found) = wait(self.look(wanted, exact, first, refused))?;
        NEXT.store(first + found.len(), Ordering::Relaxed);
        (self.found, self.first) = (found, first);
        Ok(format!("{program}\n{text}"))
    }

    async fn look(
        &self,
        wanted: Option<&str>,
        exact: bool,
        first: usize,
        refused: impl Fn(&str) -> bool,
    ) -> Result<(String, String, Vec<Found>)> {
        let programs = self.programs().await?;
        let mut windows = Vec::new();
        let mut chosen = None;
        for program in &programs {
            let fits = match wanted {
                Some(wanted) if exact => is_exactly(&program.name, wanted),
                Some(wanted) => is_called(&program.name, wanted),
                None => true,
            };
            if !fits {
                continue;
            }
            let all = self.at(&program.object).await?.get_children().await;
            let all = all.unwrap_or_default();
            let mut active = false;
            for window in &all {
                let states = async { anyhow::Ok(self.at(window).await?.get_state().await?) };
                active |= states.await.is_ok_and(|s| s.contains(State::Active));
            }
            if active || wanted.is_some() && !all.is_empty() {
                (chosen, windows) = (Some(program.name.clone()), all);
                if active {
                    break;
                }
            }
        }
        let names = || {
            let mut names: Vec<_> = programs.iter().map(|p| p.name.as_str()).collect();
            names.dedup();
            names.join(", ")
        };
        let Some(program) = chosen else {
            match wanted {
                Some(wanted) => bail!(
                    "{wanted} has no window that can be read. These programs can be: {}",
                    names()
                ),
                None => bail!("Say which `program` to read. These can be: {}", names()),
            }
        };
        ensure!(
            !refused(&program),
            "{program} is about passwords or permissions, which only the user decides. Ask them to do it."
        );
        let mut found = Vec::new();
        let mut lines = Vec::new();
        let start = Instant::now();
        // What comes first is on top.
        windows.reverse();
        let mut left = windows;
        let mut looks = 0;
        let mut whole = true;
        while let Some(object) = left.pop() {
            looks += 1;
            if lines.len() >= LINES || looks > LOOKS || start.elapsed() > TIME / 2 {
                whole = false;
                break;
            }
            // It may have gone in the meantime.
            let Ok((line, thing, inner)) = self.one(object, &program, first + found.len()).await else {
                continue;
            };
            left.extend(inner.into_iter().rev());
            // Many buttons have a label in them that says the same again.
            let said = |line: &String| line.split_once('"').map(|(_, name)| name.to_owned());
            let again = thing.is_none() && line.as_ref().and_then(said) == lines.last().and_then(said);
            lines.extend(line.filter(|_| !again));
            found.extend(thing);
        }
        if !whole {
            lines.push("[there is more, which was left out]".into());
        }
        if found.is_empty() {
            lines.push(
                "It names nothing that can be used. Take a screenshot instead, if you may.".into(),
            );
        }
        Ok((program, lines.join("\n"), found))
    }

    /// One thing: how it is listed, what is remembered of it, and what is in it.
    async fn one(
        &self,
        object: ObjectRefOwned,
        program: &str,
        number: usize,
    ) -> Result<(Option<String>, Option<Found>, Vec<ObjectRefOwned>)> {
        let it = self.at(&object).await?;
        let states = it.get_state().await?;
        // A window that is just being made shows nothing yet, but what is in it does.
        let window = matches!(it.get_role().await?, Role::Frame | Role::Window | Role::Dialog);
        if !states.contains(State::Showing) && !window {
            return Ok((None, None, Vec::new()));
        }
        let (role, name) = (it.get_role().await?, it.name().await.unwrap_or_default());
        let interfaces = it.get_interfaces().await?;
        let inner = match interfaces.contains(Interface::Accessible) {
            true => it.get_children().await.unwrap_or_default(),
            false => Vec::new(),
        };
        let proxies = it.proxies().await?;
        let writes = states.contains(State::Editable);
        let acts = interfaces.contains(Interface::Action)
            && match proxies.action().await {
                // `nactions` asks for a property that GTK 4 spells in another way.
                Ok(action) => action.get_actions().await.is_ok_and(|all| !all.is_empty()),
                Err(_) => false,
            };
        let used = writes || acts && is_used(role);
        let name = cut(&name);
        if !used && (name.is_empty() || !(window || inner.is_empty())) {
            return Ok((None, None, inner));
        }
        let mut line = match used {
            true => format!("[{number}] "),
            false => String::new(),
        };
        line += &format!("{role} {name:?}");
        if role != Role::PasswordText
            && let Ok(text) = proxies.text().await
            && let Ok(text) = text.get_text(0, LONGEST as i32).await
            && !text.trim().is_empty()
            && cut(&text) != name
        {
            line += &format!(" = {:?}", cut(&text));
        } else if let Ok(value) = proxies.value().await
            && let Ok(value) = value.current_value().await
        {
            line += &format!(" = {value}");
        }
        for said in told(states) {
            line += &format!(", {said}");
        }
        let thing = used.then(|| Found {
            object: object.clone(),
            role,
            name,
            program: program.into(),
        });
        Ok((Some(line), thing, inner))
    }

    fn number(&self, number: u64) -> Result<&Found> {
        let found = usize::try_from(number).ok().and_then(|n| self.found.get(n.checked_sub(self.first)?));
        found.with_context(|| format!("There is no element {number}. Use read again."))
    }

    /// The program an element is in.
    pub fn program_of(&self, number: u64) -> Option<&str> {
        self.number(number).ok().map(|found| found.program.as_str())
    }

    /// Makes sure that it still is what the agent has read.
    async fn same<'a>(&'a self, found: &'a Found) -> Result<AccessibleProxy<'a>> {
        let it = self.at(&found.object).await?;
        let now = async { anyhow::Ok((it.get_role().await?, it.name().await?)) }.await;
        let same = now.is_ok_and(|(role, name)| role == found.role && cut(&name) == found.name);
        ensure!(same, "The program has changed since then. Use read again.");
        Ok(it)
    }

    pub fn press(&self, number: u64, stop: &AtomicBool) -> Result<()> {
        let found = self.number(number)?;
        wait(async {
            let it = self.same(found).await?;
            let states = it.get_state().await?;
            ensure!(
                states.contains(State::Enabled) || states.contains(State::Sensitive),
                "{:?} is switched off.",
                found.name
            );
            let proxies = it.proxies().await?;
            let Ok(action) = proxies.action().await else {
                bail!("{:?} cannot be pressed, only written into.", found.name);
            };
            go_on(stop)?;
            ensure!(
                action.do_action(0).await?,
                "{:?} did not let itself be pressed.",
                found.name
            );
            Ok(())
        })
    }

    /// Replaces the text of a field. False if the program does not let others do that, but the
    /// field has the keyboard now.
    pub fn write(&self, number: u64, text: &str, stop: &AtomicBool) -> Result<bool> {
        let found = self.number(number)?;
        ensure!(
            found.role != Role::PasswordText,
            "That is a field for a password, which only the user fills in. Ask them to."
        );
        wait(async {
            let it = self.same(found).await?;
            let proxies = it.proxies().await?;
            let field = proxies.editable_text().await;
            go_on(stop)?;
            if let Ok(field) = field
                && field.set_text_contents(text).await.unwrap_or(false)
            {
                return Ok(true);
            }
            let place = proxies.component().await;
            go_on(stop)?;
            let focused = match place {
                Ok(place) => place.grab_focus().await.unwrap_or(false),
                Err(_) => false,
            };
            ensure!(focused, "Nothing can be written into {:?}.", found.name);
            Ok(false)
        })
    }

    pub fn reveal(&self, number: u64, stop: &AtomicBool) -> Result<()> {
        let found = self.number(number)?;
        wait(async {
            let proxies = self.same(found).await?.proxies().await?;
            let place = proxies.component().await?;
            go_on(stop)?;
            let done = place.scroll_to(ScrollType::Anywhere).await;
            ensure!(done.unwrap_or(false), "{:?} cannot be scrolled to.", found.name);
            Ok(())
        })
    }
}

/// Things one does something with. Others have actions as well, such as a label that can be
/// copied.
fn is_used(role: Role) -> bool {
    !matches!(
        role,
        Role::Label
            | Role::Static
            | Role::Paragraph
            | Role::Panel
            | Role::Filler
            | Role::Section
            | Role::DocumentWeb
            | Role::DocumentFrame
            | Role::Frame
            | Role::Window
            | Role::Image
    )
}

fn told(states: StateSet) -> impl Iterator<Item = &'static str> {
    let on = [
        (State::Focused, "has the keyboard"),
        (State::Checked, "checked"),
        (State::Pressed, "pressed"),
        (State::Selected, "selected"),
        (State::Expanded, "open"),
    ];
    let off = !states.contains(State::Enabled) && !states.contains(State::Sensitive);
    let on = on.into_iter().filter(move |(state, _)| states.contains(*state));
    on.map(|(_, said)| said).chain(off.then_some("switched off"))
}

fn go_on(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "The user stopped this.");
    Ok(())
}

/// Whether a program is the one that was chosen, and not one with a longer name.
pub fn is_exactly(program: &str, wanted: &str) -> bool {
    program.trim().to_lowercase() == wanted.trim().to_lowercase()
}

/// Whether a program goes by a name that was given for it.
pub fn is_called(program: &str, wanted: &str) -> bool {
    let (program, wanted) = (program.to_lowercase(), wanted.trim().to_lowercase());
    !wanted.is_empty() && program.contains(&wanted)
}

fn cut(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.chars().count() > LONGEST {
        true => text.chars().take(LONGEST).chain(['…']).collect(),
        false => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_whatever_their_case() {
        assert!(is_called("Gedit", "gedit") && is_called("org.gnome.TextEditor", "texteditor"));
        assert!(is_exactly("Code", "code") && !is_exactly("Code - Insiders", "Code"));
        assert!(!is_called("Gedit", " ") && !is_called("Gedit", "kate"));
    }

    #[test]
    fn long_text_is_cut_into_one_line() {
        assert_eq!(cut(" a\n  b "), "a b");
        assert_eq!(cut(&"ü".repeat(300)).chars().count(), LONGEST + 1);
    }
}
