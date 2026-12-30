//! Limits what commands of the API agent can do, through Landlock on Linux.
//!
//! Commands may read everything that no rule forbids, but write only in the folders of the
//! session and in a temporary folder of their own. Services that listen on local sockets, such as Docker, are out
//! of reach, since they would do things for the command that it may not do itself.

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod carry;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Off,
    /// Writes only in the folders of the session. Commands still ask first.
    Files,
    /// No network either, so commands do not have to ask if the kernel can block all of it.
    Offline,
}

/// What the commands of one session may do.
pub struct Sandbox {
    pub level: Level,
    /// What commands cannot read, outside the folders of the session.
    pub hidden: Vec<PathBuf>,
    write: Vec<PathBuf>,
    /// Folders from the settings that commands may write into as well.
    more: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    /// The repositories of these folders.
    stores: Vec<PathBuf>,
    /// What belongs to the checkout alone. For a worktree that is a place in the repository.
    /// Found before a command runs, since commands can write what leads there.
    own: Vec<PathBuf>,
    /// Stands in for the shared temporary folder and is deleted with this value.
    temp: Arc<Temp>,
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
    "/dev/tty",
    "/dev/ptmx",
    "/dev/pts",
];

impl Sandbox {
    pub fn new(level: Level, folders: &[PathBuf], more: &[PathBuf]) -> Result<Self> {
        let temp = std::env::temp_dir().join(format!("debil-commands-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp)?;
        Ok(Self::with(level, folders, more, Arc::new(Temp(temp))))
    }

    /// The same for an agent that works in other folders. They share the temporary one.
    pub fn beside(&self, folders: &[PathBuf]) -> Self {
        Self::with(self.level, folders, &self.more, self.temp.clone())
    }

    fn with(level: Level, folders: &[PathBuf], more: &[PathBuf], temp: Arc<Temp>) -> Self {
        let mut write = folders.to_vec();
        // A worktree keeps its commits in the repository it was made from.
        let stores = folders.iter().filter_map(|dir| crate::git::store(dir));
        let stores: Vec<PathBuf> = stores.collect();
        write.extend_from_slice(&stores);
        write.extend_from_slice(more);
        write.push(temp.0.clone());
        Self {
            level,
            more: more.to_vec(),
            hidden: vec![],
            write,
            folders: folders.to_vec(),
            stores,
            own: folders.iter().filter_map(|dir| own_dir(dir)).collect(),
            temp,
        }
    }

    /// Whether commands can send nothing away, so that nobody has to be asked. Older kernels
    /// let name lookups and local services through.
    pub fn is_tight(&self) -> bool {
        self.level == Level::Offline && blocks_all()
    }

    /// The files from which git, editors and agents take commands that they run later.
    fn control(&self) -> BTreeMap<PathBuf, Kept> {
        let mut files = Vec::new();
        for git in self.repositories() {
            files.extend(["config", "config.worktree", "commondir"].map(|name| git.join(name)));
            files.push(git.join("hooks"));
            let hooks = entries(&git.join("hooks")).into_iter();
            files.extend(hooks.filter(|path| path.extension().is_none_or(|e| e != "sample")));
        }
        let within = self.within();
        let mut seen = BTreeSet::new();
        for folder in &self.folders {
            files.extend([folder.join(".mcp.json"), folder.join(".git")]);
            let mut roots: Vec<_> = crate::safety::CONTROL.iter().map(|name| folder.join(name)).collect();
            // What a link leads to is found under its own name if it has one here.
            roots.sort_by_key(|root| root.is_symlink());
            for root in roots {
                control_below(&root, &within, &mut seen, &mut files);
                files.push(root);
            }
        }
        let read = |path: PathBuf| Kept::of(&path).map(|kept| (path, kept));
        files.into_iter().filter_map(read).collect()
    }

    fn repositories(&self) -> Vec<PathBuf> {
        let mut all = [&self.stores[..], &self.own].concat();
        // A command may have made one, or put another in its place.
        let new = self.folders.iter().map(|dir| dir.join(".git"));
        all.extend(new.filter(|git| git.symlink_metadata().is_ok_and(|data| data.is_dir())));
        all
    }

    pub fn watch(&self) -> Watch {
        let files = self.control();
        let roots = self.repositories().into_iter().chain(self.folders.iter().cloned());
        let roots = roots.filter_map(|dir| dir.canonicalize().ok().map(|real| (dir, real)));
        Watch {
            roots: roots.collect(),
            places: files.keys().filter_map(|path| place_of(path)).collect(),
            files,
            within: self.within(),
        }
    }

    /// Where commands may write, with links followed.
    fn within(&self) -> Vec<PathBuf> {
        self.write.iter().filter_map(|path| path.canonicalize().ok()).collect()
    }

    /// Which of these files are different now, with a diff of them.
    pub fn changed(&self, before: &Watch) -> (Vec<PathBuf>, String) {
        let now = self.control();
        let repositories = self.repositories();
        let (mut paths, mut diffs) = (Vec::new(), String::new());
        let mut names: Vec<&PathBuf> = before.files.keys().chain(now.keys()).collect();
        names.sort();
        names.dedup();
        for path in names {
            let (old, new) = (before.files.get(path), now.get(path));
            let config = path.file_name().is_some_and(|name| {
                name.to_string_lossy().starts_with("config")
                    && repositories.iter().any(|s| path.parent() == Some(s))
            });
            // Git itself notes branches there all the time.
            let programs =
                |kept: Option<&Kept>| crate::git::programs_in(kept.map_or(&[], Kept::bytes));
            let plain =
                |kept: Option<&Kept>| kept.is_none_or(|kept| matches!(kept, Kept::File(..)));
            let same = plain(old) && plain(new) && programs(old) == programs(new);
            if old == new || config && same {
                continue;
            }
            let text = |kept: Option<&Kept>| kept.map(Kept::text);
            let shown = path.display().to_string();
            let (old, new) = (text(old), text(new));
            diffs += &crate::diff::file_diff(&shown, old.as_deref(), new.as_deref());
            paths.push(path.clone());
        }
        (paths, diffs)
    }

    /// For the model, so it knows why something fails.
    pub fn about(&self) -> String {
        format!(
            " Commands run in a sandbox: they can write only in the working folders and in $TMPDIR (not \
             in /tmp){}. If a command cannot work that way, run it again with outside_sandbox set to \
             true, and the user is asked.",
            match self.level {
                Level::Offline => ", and have no network, not even to localhost",
                _ => "",
            }
        )
    }

    #[cfg(target_os = "linux")]
    pub fn apply(&self, command: &mut tokio::process::Command) -> Result<()> {
        use landlock::{
            ABI, Access as _, AccessFs, AccessNet, CompatLevel, Compatible as _, PathBeneath,
            PathFd, Ruleset, RulesetAttr as _, RulesetCreatedAttr as _, Scope,
        };
        use std::os::fd::{AsRawFd as _, OwnedFd};
        // Older kernels let files be cut to nothing or have no rules for connections. What came
        // later is used where it exists.
        let newest = ABI::V10;
        let hides = !self.hidden.is_empty();
        let mut rules = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_write(ABI::V3))?;
        if self.level == Level::Offline {
            rules = rules.handle_access(AccessNet::ConnectTcp)?;
        }
        if hides {
            rules = rules.handle_access(AccessFs::ReadFile)?;
        }
        rules = rules
            .set_compatibility(CompatLevel::BestEffort)
            .handle_access(AccessFs::from_write(newest))?
            .scope(Scope::from_all(newest))?;
        if self.level == Level::Offline {
            rules = rules.handle_access(AccessNet::ConnectSendUdp)?;
        }
        let mut rules = rules.create()?;
        let devices = DEVICES.iter().map(Path::new);
        for path in self.write.iter().map(PathBuf::as_path).chain(devices) {
            let Ok(place) = PathFd::new(path) else {
                continue;
            };
            let access = if path.is_dir() {
                AccessFs::from_write(newest)
            } else {
                AccessFs::from_file(newest) & AccessFs::from_write(newest)
            };
            rules = rules.add_rule(PathBeneath::new(place, access))?;
        }
        if hides {
            let own = self.write.iter().cloned();
            for path in around(&self.hidden).into_iter().chain(own) {
                if let Ok(place) = PathFd::new(&path) {
                    rules = rules.add_rule(PathBeneath::new(place, AccessFs::ReadFile))?;
                }
            }
        }
        let Some(rules): Option<OwnedFd> = rules.into() else {
            bail!("the kernel did not take the rules of the sandbox");
        };
        command.env("TMPDIR", &self.temp.0);
        // Only plain system calls are safe between fork and exec.
        unsafe {
            command.pre_exec(move || {
                let fd = rules.as_raw_fd();
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                    || libc::syscall(libc::SYS_landlock_restrict_self, fd, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub fn apply(&self, _: &mut tokio::process::Command) -> Result<()> {
        bail!("the sandbox only works on Linux")
    }
}

/// Files from which programs take commands, as they were before something ran.
pub struct Watch {
    files: BTreeMap<PathBuf, Kept>,
    /// Where these files really are.
    places: BTreeSet<PathBuf>,
    /// The folders they were looked for in, and where those really are.
    roots: Vec<(PathBuf, PathBuf)>,
    /// Where commands may write. Nothing else is touched to put a file back.
    within: Vec<PathBuf>,
}

/// What was in the way when files were put back.
#[derive(Default)]
struct Asides {
    /// One in each folder that had something in the way.
    folders: Vec<PathBuf>,
    /// Where each thing was, and where it is now.
    kept: Vec<(PathBuf, PathBuf)>,
}

/// Tells where things are now, to be put after a sentence without its full stop.
pub fn moved_text(kept: &[(PathBuf, PathBuf)]) -> String {
    let each = kept.iter().map(|(was, now)| format!("{} is now {}", was.display(), now.display()));
    let each: Vec<String> = each.collect();
    match each.is_empty() {
        true => String::new(),
        false => format!(". What was in the way was kept: {}", each.join(", ")),
    }
}

#[derive(Clone, PartialEq)]
enum Kept {
    /// With its rights.
    File(Vec<u8>, u32),
    /// With where it led in the end and what was there, if there was anything.
    Link(PathBuf, Option<PathBuf>, Option<Box<Kept>>),
    /// There, but nobody may read it. A command cannot choose the time of the last change.
    Closed(String),
    /// Where it really is.
    Folder(PathBuf),
}

impl Kept {
    /// What is there itself. A folder is only the files in it.
    fn of(path: &Path) -> Option<Self> {
        match std::fs::read_link(path) {
            Ok(target) => {
                let real = path.canonicalize().ok();
                Some(Kept::Link(target, real, Kept::at(path).map(Box::new)))
            }
            Err(_) => Kept::at(path).filter(|kept| !matches!(kept, Kept::Folder(_))),
        }
    }

    fn at(path: &Path) -> Option<Self> {
        let data = path.metadata().ok()?;
        if data.is_dir() {
            return path.canonicalize().ok().map(Kept::Folder);
        }
        // Reading a pipe would wait for ever.
        let bytes = data.is_file().then(|| std::fs::read(path).ok()).flatten();
        #[cfg(unix)]
        let stamp = {
            use std::os::unix::fs::MetadataExt as _;
            format!("{} {} {}", data.ino(), data.ctime(), data.ctime_nsec())
        };
        #[cfg(not(unix))]
        let stamp = format!("{:?} {}", data.modified().ok(), data.len());
        #[cfg(unix)]
        let rights = std::os::unix::fs::PermissionsExt::mode(&data.permissions()) & 0o777;
        #[cfg(not(unix))]
        let rights = 0;
        Some(bytes.map_or(Kept::Closed(stamp), |bytes| Kept::File(bytes, rights)))
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Kept::File(bytes, _) => bytes,
            Kept::Link(_, _, inner) => inner.as_ref().map_or(&[], |inner| inner.bytes()),
            Kept::Closed(_) | Kept::Folder(_) => &[],
        }
    }

    fn text(&self) -> String {
        match self {
            Kept::File(bytes, rights) => {
                format!("(rights {rights:o})\n{}", String::from_utf8_lossy(bytes))
            }
            Kept::Link(target, real, inner) => {
                let inner = inner.as_ref().map(|inner| inner.text()).unwrap_or_default();
                let real = real.as_ref().map(|real| format!(", which is {}", real.display()));
                format!("(a link to {}{})\n{inner}", target.display(), real.unwrap_or_default())
            }
            Kept::Closed(_) => "(a file that cannot be read)\n".into(),
            Kept::Folder(place) => format!("(the folder {})\n", place.display()),
        }
    }
}

impl Watch {
    /// Puts back all it can. Fails if something is left. What is in the way is never deleted, since
    /// a command may have moved it there. Returns where it was and where it is now.
    pub fn restore(&self, paths: &[PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut asides = Asides::default();
        // What is behind a new link may look as before, and goes away with it.
        let below = self.files.keys().filter(|file| paths.iter().any(|path| file.starts_with(path)));
        // In this order a link comes before what is behind it.
        let all: BTreeSet<&PathBuf> = paths.iter().chain(below).collect();
        let mut failed: Vec<(&PathBuf, anyhow::Error)> = Vec::new();
        for path in all {
            // What a wrong link leads to is not ours.
            if failed.iter().any(|(above, _)| path.starts_with(above)) {
                continue;
            }
            if let Err(error) = self.put_back(path, &mut asides) {
                failed.push((path, error));
            }
        }
        for folder in &asides.folders {
            // Only if nothing is in it.
            let _ = std::fs::remove_dir(folder);
        }
        match failed.into_iter().next() {
            None => Ok(asides.kept),
            Some((_, error)) => bail!("{error:#}{}", moved_text(&asides.kept)),
        }
    }

    /// Opens the folder of a file, and gives the file a path that stays in that folder even if
    /// a process that is still there puts a link in its place.
    fn hold(&self, path: &Path) -> Result<(std::fs::File, PathBuf)> {
        let (dir, name) = (path.parent(), path.file_name());
        let (dir, name) = dir.zip(name).context("this is no file")?;
        let mut open = std::fs::File::options();
        open.read(true);
        #[cfg(target_os = "linux")]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_PATH | libc::O_DIRECTORY);
        let held = open.open(dir)?;
        #[cfg(target_os = "linux")]
        let dir = {
            use std::os::fd::AsRawFd as _;
            &PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd()))
        };
        self.inside(&dir.canonicalize()?, path)?;
        Ok((held, dir.join(name)))
    }

    fn inside(&self, real: &Path, path: &Path) -> Result<()> {
        let inside = self.within.iter().any(|root| real.starts_with(root));
        ensure!(inside, "{} leads out of the folders now", path.display());
        Ok(())
    }

    /// Moves what is there as a whole into a new folder of its own, in which no program looks for
    /// settings.
    fn set_aside(&self, place: &Path, asides: &mut Asides) -> Result<()> {
        if place.symlink_metadata().is_err() {
            return Ok(());
        }
        let real = place_of(place).context("its folder is gone")?;
        let roots = self.within.iter().filter(|root| real.starts_with(root) && real != **root);
        let root = roots.max_by_key(|root| root.components().count());
        let root: &Path = root.with_context(|| format!("{} is out of the folders", real.display()))?;
        let known = asides.folders.iter().find(|dir| dir.parent() == Some(root)).cloned();
        let folder = match known {
            Some(folder) => folder,
            None => {
                let folder = tempfile::Builder::new().prefix("undone-").tempdir_in(root)?.keep();
                asides.folders.push(folder.clone());
                folder
            }
        };
        let number = format!("{}-", asides.kept.len() + 1);
        // This one goes away again if nothing gets there.
        let own = tempfile::Builder::new().prefix(&number).tempdir_in(folder)?;
        // `.git` and `.claude` would still be found by their names.
        let name = real.file_name().and_then(|name| name.to_str());
        let name = name.map(|name| name.trim_start_matches('.')).filter(|name| !name.is_empty());
        let kept = own.path().join(name.unwrap_or("file"));
        let (_held, spot) = self.hold(&kept)?;
        let problem = || format!("{} could not be moved away", real.display());
        let far = match std::fs::rename(place, &spot) {
            Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => true,
            moved => {
                moved.with_context(problem)?;
                false
            }
        };
        if far {
            carry::copy(place, &spot).and_then(|()| carry::compare(place, &spot)).with_context(problem)?;
        }
        // From here on it may be the only one.
        let _ = own.keep();
        asides.kept.push((real.clone(), kept));
        if far {
            carry::remove(place, &spot).with_context(problem)?;
        }
        Ok(())
    }

    fn put_back(&self, path: &Path, asides: &mut Asides) -> Result<()> {
        let old = self.files.get(path);
        // It may have come back or gone with a link above it.
        if Kept::of(path).as_ref() == old {
            return Ok(());
        }
        // It was there before, under another name that is put back by itself.
        if old.is_none() && place_of(path).is_some_and(|place| self.places.contains(&place)) {
            return Ok(());
        }
        // A folder on the way may be a link by now.
        let above = path.ancestors().skip(1).find_map(|dir| dir.canonicalize().ok());
        self.inside(&above.unwrap_or_default(), path)?;
        let elsewhere = self.roots.iter().any(|(dir, real)| {
            path != dir && path.starts_with(dir) && dir.canonicalize().is_ok_and(|now| now != *real)
        });
        ensure!(!elsewhere, "{} is in another folder now", path.display());
        let closed = matches!(old, Some(Kept::Closed(_)));
        ensure!(!closed, "{} could not be read before", path.display());
        if let Some(dir) = path.parent() {
            match old {
                Some(_) => std::fs::create_dir_all(dir)?,
                None if !dir.is_dir() => return Ok(()),
                None => {}
            }
        }
        let (_held, place) = self.hold(path)?;
        let link = std::fs::read_link(&place).ok();
        let stays = matches!(old, Some(Kept::Link(target, ..)) if link.as_ref() == Some(target));
        // A folder that took the place of the link to it goes back to where it was.
        let home = match old {
            Some(Kept::Link(_, Some(real), Some(inner)))
                if matches!(**inner, Kept::Folder(_))
                    && link.is_none()
                    && place.is_dir()
                    && real.symlink_metadata().is_err() =>
            {
                self.hold(real).ok()
            }
            _ => None,
        };
        // If it cannot, it is moved away like all else.
        let back = home.is_some_and(|(_held, home)| std::fs::rename(&place, home).is_ok());
        if !back && !stays {
            self.set_aside(&place, asides)?;
        }
        match old {
            None | Some(Kept::Closed(_) | Kept::Folder(_)) => Ok(()),
            Some(Kept::File(bytes, rights)) => replace(&place, bytes, *rights),
            #[cfg(not(unix))]
            Some(Kept::Link(..)) => bail!("{} was a link", path.display()),
            #[cfg(unix)]
            Some(Kept::Link(target, before, inner)) => {
                if !stays {
                    std::os::unix::fs::symlink(target, &place)?;
                }
                // The files that were in the folder come after this.
                if let Some(Kept::Folder(real)) = inner.as_deref()
                    && !real.exists()
                    && let Some(above) = real.ancestors().find_map(|dir| dir.canonicalize().ok())
                    && self.inside(&above, path).is_ok()
                {
                    std::fs::create_dir_all(real)?;
                }
                if Kept::of(&place).as_ref() == old {
                    return Ok(());
                }
                let written = match (place.canonicalize(), inner.as_deref()) {
                    // Another link on the way may lead to another file now, which is not ours.
                    (Ok(real), Some(Kept::File(bytes, rights)))
                        if before.as_ref() == Some(&real) && !real.is_dir() =>
                    {
                        self.hold(&real).and_then(|(_held, real)| {
                            self.set_aside(&real, asides)?;
                            replace(&real, bytes, *rights)
                        })
                    }
                    _ => Err(anyhow::anyhow!("it leads to something else now")),
                };
                written.or_else(|error| {
                    self.set_aside(&place, asides)?;
                    bail!("{} was taken away: {error:#}", path.display())
                })
            }
        }
    }
}

/// Where something is, with the links above it followed, but not itself if it is one.
fn place_of(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

/// Puts a file where nothing is. If something came there meanwhile, that stays.
fn replace(path: &Path, bytes: &[u8], rights: u32) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(path))?;
    std::io::Write::write_all(&mut file, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.as_file().set_permissions(std::fs::Permissions::from_mode(rights))?;
    }
    #[cfg(not(unix))]
    let _ = rights;
    file.persist_noclobber(path)?;
    Ok(())
}

/// The git folder of a checkout itself. A worktree names it in a file.
fn own_dir(folder: &Path) -> Option<PathBuf> {
    let git = folder.ancestors().map(|dir| dir.join(".git")).find(|git| git.exists())?;
    match std::fs::read_to_string(&git) {
        Ok(text) => Some(git.parent()?.join(text.strip_prefix("gitdir:")?.trim())),
        Err(_) => Some(git),
    }
}

/// All files below a folder of settings, also behind links as long as commands can write there.
/// Sorted, so that a folder with two names is always found under the same one.
// ponytail: they are all read before and after each command, however large they are.
fn control_below(dir: &Path, within: &[PathBuf], seen: &mut BTreeSet<PathBuf>, files: &mut Vec<PathBuf>) {
    let Ok(real) = dir.canonicalize() else { return };
    if !within.iter().any(|root| real.starts_with(root)) || !seen.insert(real) {
        return;
    }
    let mut found = entries(dir);
    found.sort();
    // The worktrees that agents keep there hold ordinary files.
    for path in found.into_iter().filter(|path| crate::safety::is_control(path)) {
        if path.is_dir() {
            control_below(&path, within, seen, files);
        }
        files.push(path);
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let list = std::fs::read_dir(dir).into_iter().flatten().flatten();
    list.map(|entry| entry.path()).collect()
}

/// Everything but these places, in as few pieces as possible. What appears later beside one of
/// them is missing, which is the safe side.
#[cfg(target_os = "linux")]
fn around(hidden: &[PathBuf]) -> Vec<PathBuf> {
    let (mut open, mut left) = (Vec::new(), vec![PathBuf::from("/")]);
    while let Some(path) = left.pop() {
        if hidden.iter().any(|h| path.starts_with(h)) {
            continue;
        }
        match hidden.iter().any(|h| h.starts_with(&path)) {
            // A link would open what it leads to. That has a path of its own.
            true => left.extend(entries(&path).into_iter().filter(|p| !p.is_symlink())),
            false => open.push(path),
        }
    }
    open
}

/// How much the kernel can do; 0 or less if nothing.
#[cfg(target_os = "linux")]
fn version() -> i64 {
    const VERSION: libc::c_uint = 1;
    let none = std::ptr::null::<u8>();
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, none, 0usize, VERSION) }
}

/// Whether the kernel can cut commands off from everything: connections, name lookups and the
/// services on local sockets.
pub fn blocks_all() -> bool {
    #[cfg(target_os = "linux")]
    return version() >= 10;
    #[cfg(not(target_os = "linux"))]
    false
}

/// Why a level cannot be used on this computer, if so.
pub fn problem(level: Level) -> Option<&'static str> {
    if level == Level::Off {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        match version() {
            ..=0 => Some("This kernel has no Landlock, which the sandbox needs."),
            1..=2 => Some("The sandbox needs Linux 6.2 or newer."),
            3 if level == Level::Offline => Some("Blocking the network needs Linux 6.7 or newer."),
            _ => None,
        }
    }
    #[cfg(not(target_os = "linux"))]
    Some("The sandbox only works on Linux.")
}

/// Whether a failed command looks as if the sandbox stopped it.
pub fn looks_blocked(output: &str) -> bool {
    const SIGNS: &[&str] = &[
        "Permission denied",
        "Operation not permitted",
        "Read-only file system",
        "Could not resolve host",
        "Could not connect to",
        "Failed to connect",
        "Temporary failure in name resolution",
        "Network is unreachable",
        "EACCES",
        "EPERM",
        "error sending request",
    ];
    SIGNS.iter().any(|sign| output.contains(sign))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn settings_are_watched_at_any_depth() {
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().canonicalize().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        write(".claude/hooks/check.sh", "old");
        write(".claude/worktrees/a/main.rs", "old");
        write(".debil/rules/a.md", "old");
        write("shared/run.sh", "old");
        std::os::unix::fs::symlink("../shared", dir.join(".claude/skills")).unwrap();
        // It leads back to where it is.
        std::os::unix::fs::symlink("..", dir.join(".claude/hooks/up")).unwrap();
        let fence = Sandbox::new(Level::Files, std::slice::from_ref(&dir), &[]).unwrap();
        for (name, old, found) in [
            (".claude/hooks/check.sh", Some("old"), ".claude/hooks/check.sh"),
            (".debil/rules/a.md", Some("old"), ".debil/rules/a.md"),
            (".claude/commands/deep/new.md", None, ".claude/commands/deep/new.md"),
            ("shared/run.sh", Some("old"), "run.sh"),
        ] {
            let before = fence.watch();
            assert!(fence.changed(&before).0.is_empty(), "{name}");
            write(name, "new");
            let (paths, _) = fence.changed(&before);
            assert!(paths.len() == 1 && paths[0].ends_with(found), "{name}: {paths:?}");
            before.restore(&paths).unwrap();
            assert_eq!(read(name).as_deref(), old, "{name}");
        }
        // A file that became a folder is a file again.
        let before = fence.watch();
        std::fs::remove_file(dir.join(".debil/rules/a.md")).unwrap();
        write(".debil/rules/a.md/b", "new");
        let asides = before.restore(&fence.changed(&before).0).unwrap();
        assert_eq!(read(".debil/rules/a.md").as_deref(), Some("old"));
        assert_eq!(std::fs::read(asides[0].1.join("b")).unwrap(), b"new");
        let before = fence.watch();
        write(".claude/worktrees/a/main.rs", "new");
        assert!(fence.changed(&before).0.is_empty());
    }

    #[test]
    fn undoing_a_link_keeps_what_it_leads_to() {
        use std::os::unix::fs::symlink;
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().canonicalize().unwrap();
        let at = |name: &str| dir.join(name);
        let text = |name: &str| std::fs::read_to_string(at(name)).ok();
        for folder in ["shared", "other", ".vscode", ".git"] {
            std::fs::create_dir(at(folder)).unwrap();
        }
        for file in ["shared/run.sh", "other/run.sh", "other/more.sh", ".vscode/tasks.json"] {
            std::fs::write(at(file), file).unwrap();
        }
        // The snapshot does not hold this one.
        std::fs::create_dir_all(at("shared/worktrees/a")).unwrap();
        std::fs::write(at("shared/worktrees/a/main.rs"), "work").unwrap();
        let fence = Sandbox::new(Level::Files, std::slice::from_ref(&dir), &[]).unwrap();
        let undo = |change: &dyn Fn()| {
            let before = fence.watch();
            change();
            let paths = fence.changed(&before).0;
            assert!(!paths.is_empty());
            let done = before.restore(&paths);
            if done.is_ok() {
                assert!(fence.changed(&before).0.is_empty());
            }
            for file in ["other/run.sh", "other/more.sh", ".vscode/tasks.json"] {
                assert_eq!(text(file).as_deref(), Some(file));
            }
            done
        };
        // New links to a folder that was there.
        for link in [".claude", ".vscode/more", ".git/hooks"] {
            undo(&|| symlink(at("shared"), at(link)).unwrap()).unwrap();
            assert!(!at(link).is_symlink(), "{link}");
            assert_eq!(text("shared/run.sh").as_deref(), Some("shared/run.sh"), "{link}");
        }
        // The folder itself moved away behind a link.
        undo(&|| {
            std::fs::rename(at(".vscode"), at("moved")).unwrap();
            symlink("moved", at(".vscode")).unwrap();
        })
        .unwrap();
        assert!(!at(".vscode").is_symlink());

        // Links that were there, two of them to one folder.
        symlink("shared", at(".claude")).unwrap();
        symlink("shared", at(".codex")).unwrap();
        let remove = |name: &str| std::fs::remove_file(at(name)).unwrap();
        undo(&|| remove(".claude")).unwrap();
        undo(&|| {
            remove(".claude");
            symlink("other", at(".claude")).unwrap();
        })
        .unwrap();
        undo(&|| {
            remove(".claude");
            std::fs::rename(at("shared"), at(".claude")).unwrap();
        })
        .unwrap();
        for link in [".claude", ".codex"] {
            assert_eq!(std::fs::read_link(at(link)).unwrap(), Path::new("shared"));
        }
        assert_eq!(text("shared/run.sh").as_deref(), Some("shared/run.sh"));
        assert_eq!(text("shared/worktrees/a/main.rs").as_deref(), Some("work"));
        // The same with another folder where that one was.
        let asides = undo(&|| {
            remove(".claude");
            std::fs::rename(at("shared"), at(".claude")).unwrap();
            std::fs::create_dir(at("shared")).unwrap();
        })
        .unwrap();
        assert_eq!(text("shared/run.sh").as_deref(), Some("shared/run.sh"));
        assert_eq!(std::fs::read(asides[0].1.join("worktrees/a/main.rs")).unwrap(), b"work");
        // Now the links lead elsewhere without a change of their own.
        let done = undo(&|| {
            std::fs::rename(at("shared"), at("away")).unwrap();
            symlink("other", at("shared")).unwrap();
        });
        assert!(done.is_err());
        assert_eq!(text("away/run.sh").as_deref(), Some("shared/run.sh"));
    }

    #[test]
    fn undoing_deletes_and_overwrites_no_other_file() {
        use std::os::unix::fs::symlink;
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().canonicalize().unwrap();
        let at = |name: &str| dir.join(name);
        let text = |place: PathBuf| std::fs::read_to_string(place).unwrap();
        for folder in ["tree/.claude/hooks", "tree/shared", "gits/x", "other"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        for (file, content) in [
            ("tree/.git", "gitdir: ../gits/x"),
            ("gits/x/commondir", "old"),
            ("other/commondir", "mine"),
            ("tree/shared/v1", "one"),
            ("tree/shared/v2", "two"),
            ("tree/.claude/settings.json", "old"),
            ("tree/notes", "notes"),
            ("tree/more", "more"),
        ] {
            std::fs::write(at(file), content).unwrap();
        }
        symlink("v1", at("tree/shared/current")).unwrap();
        symlink("../../shared/current", at("tree/.claude/hooks/run")).unwrap();
        let fence = Sandbox::new(Level::Files, &[at("tree")], std::slice::from_ref(&dir)).unwrap();

        // Files of the person that a command moved among the settings.
        let before = fence.watch();
        std::fs::rename(at("tree/notes"), at("tree/.claude/settings.json")).unwrap();
        std::fs::rename(at("tree/more"), at("tree/.claude/hooks/more")).unwrap();
        let asides = before.restore(&fence.changed(&before).0).unwrap();
        assert!(fence.changed(&before).0.is_empty());
        assert_eq!(text(at("tree/.claude/settings.json")), "old");
        assert!(!at("tree/.claude/hooks/more").exists());
        let kept = |name: &str| {
            let found = asides.iter().find(|(was, _)| *was == at(name));
            text(found.unwrap().1.clone())
        };
        assert_eq!(kept("tree/.claude/settings.json"), "notes");
        assert_eq!(kept("tree/.claude/hooks/more"), "more");

        // Names that differ only in what makes them hidden.
        let pair = ["tree/.claude/.settings.json", "tree/.claude/dot.settings.json", "tree/.claude/settings.json"];
        for name in pair {
            std::fs::write(at(name), "old").unwrap();
        }
        let before = fence.watch();
        for name in pair {
            std::fs::write(at(name), name).unwrap();
        }
        let asides = before.restore(&fence.changed(&before).0).unwrap();
        for name in pair {
            assert_eq!(text(at(name)), "old");
            let found = asides.iter().find(|(was, _)| *was == at(name));
            assert_eq!(text(found.unwrap().1.clone()), name);
        }

        // A link on the way leads to another file.
        let before = fence.watch();
        std::fs::remove_file(at("tree/shared/current")).unwrap();
        symlink("v2", at("tree/shared/current")).unwrap();
        assert!(before.restore(&fence.changed(&before).0).is_err());
        assert_eq!(text(at("tree/shared/v1")), "one");
        assert_eq!(text(at("tree/shared/v2")), "two");

        // The folder of git itself is another one.
        let before = fence.watch();
        std::fs::rename(at("gits/x"), at("gits/y")).unwrap();
        symlink("../other", at("gits/x")).unwrap();
        let (paths, _) = fence.changed(&before);
        assert!(!paths.is_empty());
        assert!(before.restore(&paths).is_err());
        assert_eq!(text(at("other/commondir")), "mine");
    }

    #[tokio::test]
    async fn commands_stay_in_their_folders_and_off_the_network() {
        if let Some(problem) = problem(Level::Offline) {
            eprintln!("skipped: {problem}");
            return;
        }
        let (work, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(other.path().join("a.txt"), "old").unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = other.path().join("s");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let out = other.path().display().to_string();
        let run = async |level, line: &str| {
            let sandbox = Sandbox::new(level, &[work.path().into()], &[]).unwrap();
            crate::process::run_shell(
                line,
                work.path(),
                &[],
                Some(&sandbox),
                std::time::Duration::from_secs(20),
                10_000,
            )
            .await
            .unwrap()
        };
        for level in [Level::Files, Level::Offline] {
            let good = run(
                level,
                &format!(
                    "set -e; echo hi >b.txt; mkdir -p d; mv b.txt d/; cat {out}/a.txt >/dev/null; \
                     echo x >$TMPDIR/t; (echo pipe | cat)"
                ),
            )
            .await;
            assert_eq!((good.code, good.text.trim()), (Some(0), "pipe"));
            for bad in [
                format!("echo new >{out}/a.txt"),
                format!(": >{out}/a.txt"),
                format!("truncate -s0 {out}/a.txt"),
                format!("rm {out}/a.txt"),
                format!("mv {out}/a.txt ."),
                format!("ln -s {out} link && echo new >link/a.txt"),
                format!("bash -c 'touch {out}/new'"),
                format!("kill {}", std::process::id()),
            ] {
                let result = run(level, &bad).await;
                assert_ne!(result.code, Some(0), "{bad}: {}", result.text);
                assert!(looks_blocked(&result.text), "{bad}: {}", result.text);
                let _ = std::fs::remove_file(work.path().join("link"));
            }
        }
        let (repo, trees) = (crate::git::tests::repo(), tempfile::tempdir().unwrap());
        std::fs::write(repo.path().join("a"), "1").unwrap();
        crate::git::commit_all(repo.path(), "first").unwrap();
        let tree = crate::git::create_worktree(repo.path(), trees.path(), "x").unwrap();
        let fence = Sandbox::new(Level::Offline, std::slice::from_ref(&tree.path), &[]).unwrap();
        let line = "echo 2 >a && git commit -qam second && ! touch ../../out";
        let time = std::time::Duration::from_secs(20);
        let done = crate::process::run_shell(line, &tree.path, &[], Some(&fence), time, 9999).await;
        let done = done.unwrap();
        assert_eq!(done.code, Some(0), "{}", done.text);
        let (link, before) = (tree.path.join(".git"), fence.watch());
        let old = std::fs::read(&link).unwrap();
        let own = PathBuf::from(String::from_utf8_lossy(&old)["gitdir: ".len()..].trim());
        let common = std::fs::read(own.join("commondir")).unwrap();
        assert!(fence.changed(&before).0.is_empty());
        for line in [
            format!("echo 'gitdir: {out}' >.git"),
            "rm .git; mkdir -p .git/objects".into(),
            format!("echo {out} >{}/commondir", own.display()),
            format!("printf '[core]\\nfsmonitor = x\\n' >{}/config.worktree", own.display()),
            format!("rm .git; ln -s {out} .git"),
        ] {
            let done = crate::process::run_shell(&line, &tree.path, &[], Some(&fence), time, 9999);
            assert_eq!(done.await.unwrap().code, Some(0), "{line}");
            let (paths, _) = fence.changed(&before);
            assert!(!paths.is_empty(), "{line}");
            before.restore(&paths).unwrap();
            assert_eq!(std::fs::read(&link).unwrap(), old, "{line}");
            assert_eq!(std::fs::read(own.join("commondir")).unwrap(), common, "{line}");
        }
        assert!(!own.join("config.worktree").exists());

        std::fs::write(other.path().join("commondir"), "mine").unwrap();
        std::fs::create_dir(other.path().join("hooks")).unwrap();
        std::fs::write(other.path().join("hooks/x"), "mine").unwrap();
        let plain = tempfile::tempdir().unwrap();
        let fence = Sandbox::new(Level::Files, &[plain.path().into()], &[]).unwrap();
        for (line, seen) in [
            ("git init -q".to_owned(), false),
            (format!("echo {out} >.git/commondir"), true),
            ("printf '[core]\\nfsmonitor = x\\n' >>.git/config".into(), true),
            (format!("rm -rf .git; echo 'gitdir: {out}' >.git"), true),
            (format!("rm -rf .git; ln -s {out} .git"), true),
            (format!("rm -rf .git; mkdir .git; ln -s {out}/hooks .git/hooks"), true),
        ] {
            let before = fence.watch();
            let done = crate::process::run_shell(&line, plain.path(), &[], Some(&fence), time, 9999);
            assert_eq!(done.await.unwrap().code, Some(0), "{line}");
            let (paths, _) = fence.changed(&before);
            assert_eq!(!paths.is_empty(), seen, "{line}: {paths:?}");
            let _ = before.restore(&paths);
            for file in ["commondir", "hooks/x"] {
                assert_eq!(std::fs::read(other.path().join(file)).unwrap(), b"mine", "{line}");
            }
        }
        std::fs::remove_dir_all(plain.path().join(".git")).unwrap();
        let first = "git init -q; mkdir -p .git/hooks; echo old >hook; ln -s ../../hook .git/hooks/x; \
                     cp .git/config copy; chmod 600 .git/config; echo no >.git/hooks/off";
        let shell = async |line: &str| {
            crate::process::run_shell(line, plain.path(), &[], Some(&fence), time, 9999).await
        };
        shell(first).await.unwrap();
        for line in [
            "echo new >hook",
            "rm .git/config; ln -s ../copy .git/config",
            "echo evil >.git/hooks/y; chmod 111 .git/hooks/y",
            "chmod +x .git/hooks/off",
            "echo evil >.git/hooks/off; chmod +x .git/hooks/off",
            "chmod +x hook",
        ] {
            let before = fence.watch();
            assert_eq!(shell(line).await.unwrap().code, Some(0), "{line}");
            let (paths, diff) = fence.changed(&before);
            assert_eq!(line.contains("+x"), diff.contains("+(rights 7"), "{line}: {diff}");
            assert!(!paths.is_empty(), "{line}");
            before.restore(&paths).unwrap();
            assert!(fence.changed(&before).0.is_empty(), "{line}");
        }
        assert_eq!(std::fs::read(plain.path().join("hook")).unwrap(), b"old\n");
        let rights = plain.path().join(".git/config").metadata().unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&rights) & 0o777, 0o600);
        // Each time the hook is there again, or is gone.
        for line in ["rm hook; mkfifo hook", "rm hook; echo evil >hook; chmod 111 hook", "rm hook; ln copy hook"] {
            let before = fence.watch();
            shell(line).await.unwrap();
            before.restore(&fence.changed(&before).0).unwrap();
            assert_eq!(std::fs::read(plain.path().join(".git/hooks/x")).unwrap(), b"old\n", "{line}");
        }
        assert_ne!(std::fs::read(plain.path().join("copy")).unwrap(), b"old\n", "another name of the file");
        let before = fence.watch();
        shell("rm hook; mkdir hook").await.unwrap();
        assert!(before.restore(&fence.changed(&before).0).is_err());
        assert!(plain.path().join(".git/hooks/x").symlink_metadata().is_err());
        shell("ln -s ../../gone .git/hooks/z").await.unwrap();
        for line in ["echo evil >gone; chmod 111 gone", "rm -f gone; mkdir gone", "rmdir gone; mkfifo gone"] {
            let before = fence.watch();
            assert_eq!(shell(line).await.unwrap().code, Some(0), "{line}");
            let (paths, _) = fence.changed(&before);
            assert!(paths.iter().any(|path| path.ends_with("hooks/z")), "{line}");
        }
        let before = fence.watch();
        shell("rmdir gone 2>/dev/null; rm -f gone; echo evil >gone; chmod 111 gone").await.unwrap();
        assert!(before.restore(&fence.changed(&before).0).is_err());
        assert!(plain.path().join(".git/hooks/z").symlink_metadata().is_err(), "a hook nobody can read");
        // Only newer kernels can do this, and it takes a program that can talk to a socket.
        let talk = format!(
            "python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect(\"{}\")'",
            socket.display()
        );
        let can = std::process::Command::new("sh")
            .args(["-c", &talk])
            .status();
        if version() >= 9 && can.is_ok_and(|s| s.success()) {
            assert_ne!(run(Level::Files, &talk).await.code, Some(0));
        }
        let port = server.local_addr().unwrap().port();
        let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
        assert_eq!(run(Level::Files, &connect).await.code, Some(0));
        assert_ne!(run(Level::Offline, &connect).await.code, Some(0));
        assert_eq!(std::fs::read(other.path().join("a.txt")).unwrap(), b"old");
        assert!(!other.path().join("new").exists());
    }
}
