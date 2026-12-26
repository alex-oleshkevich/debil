//! The log, and the text people send along when something went wrong.

use crate::model::Model;
use debil_core::config::home;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write};
use std::path::{Path, PathBuf};

const LARGEST: u64 = 4_000_000;
/// The end of the log is what matters.
const SHOWN: u64 = 200_000;

fn log_file(root: &Path) -> PathBuf {
    root.join("debil.log")
}

/// Writes to the terminal and to the file.
struct Both(File);

impl Write for Both {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(bytes);
        self.0.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Starts the log. The last one is kept beside it when it gets too long.
pub fn start_log(root: &Path) {
    let file = log_file(root);
    if file.metadata().is_ok_and(|file| file.len() > LARGEST) {
        let _ = std::fs::rename(&file, root.join("debil.log.old"));
    }
    let open = std::fs::create_dir_all(root)
        .and_then(|()| OpenOptions::new().create(true).append(true).open(&file));
    let mut log =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"));
    match open {
        Ok(open) => {
            let both = Box::new(Both(open));
            log.target(env_logger::Target::Pipe(both)).init();
        }
        Err(error) => {
            log.init();
            log::warn!("no log file: {}: {error}", file.display());
        }
    }
}

/// Versions, settings and the end of the log. Without keys, headers, arguments or variables of
/// agents, and without the name of the home folder.
pub fn text(model: &Model) -> String {
    let settings = &model.settings;
    let mut out = format!(
        "debil {}\n{}, {}\n",
        env!("CARGO_PKG_VERSION"),
        os_info::get(),
        std::env::consts::ARCH
    );
    for name in ["XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"] {
        if let Ok(value) = std::env::var(name) {
            let _ = writeln!(out, "{name}: {value}");
        }
    }
    let _ = writeln!(
        out,
        "{} sessions, {} workspaces, {} running\n\nAgents",
        model.sessions.len(),
        model.spaces.len(),
        model.running()
    );
    for agent in &settings.agents {
        let state = match (agent.enabled, agent.installed()) {
            (false, _) => "off",
            (true, Some(false)) => "on, program not found",
            _ => "on",
        };
        let command = Path::new(&agent.command).file_name().unwrap_or_default();
        let command = command.to_string_lossy();
        let _ = writeln!(
            out,
            "  {} ({:?} {command}): {state}",
            agent.id, agent.backend
        );
    }
    let _ = writeln!(
        out,
        "\nSettings\n  theme {:?}, text {} px, code {:?}\n  fonts {:?}, {:?}\n  shortcuts {:?}\n\nLog",
        settings.appearance,
        settings.font_size,
        settings.code_font_size,
        settings.font,
        settings.code_font,
        settings.keys
    );
    out.push_str(&end(&log_file(&model.store.root), SHOWN));
    without_home(&out, &home())
}

/// The last lines of a file, or why there are none.
fn end(path: &Path, most: u64) -> String {
    let read = || -> std::io::Result<String> {
        let mut file = File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(most);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![];
        file.read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Ok(match (start, text.split_once('\n')) {
            (1.., Some((_, rest))) => rest.to_owned(),
            _ => text,
        })
    };
    read().unwrap_or_else(|error| format!("{error}\n"))
}

fn without_home(text: &str, home: &Path) -> String {
    match home.to_str() {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_report_ends_with_whole_lines_and_names_no_home() {
        let path = std::env::temp_dir().join(format!("debil-log-{}", std::process::id()));
        std::fs::write(&path, "first line\nsecond /home/x/a\nthird\n").unwrap();
        assert_eq!(end(&path, 27), "second /home/x/a\nthird\n");
        assert_eq!(end(&path, 1000).lines().count(), 3);
        std::fs::remove_file(&path).unwrap();
        assert!(!end(&path, 1000).is_empty());
        assert_eq!(without_home("in /home/x/a", Path::new("/home/x")), "in ~/a");
        assert_eq!(without_home("/a", Path::new("/")), "/a");
    }
}
