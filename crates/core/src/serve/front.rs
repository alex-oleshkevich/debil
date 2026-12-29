//! What ssh starts. It finds the server or starts one, and then only carries lines.

use super::daemon::{home, open_only_to_us, version};
use super::{Down, PROTOCOL, READY, Up};
use anyhow::{Context as _, Result, bail};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a server may take to start or to end.
const PATIENCE: Duration = Duration::from_secs(15);

pub fn front() -> Result<()> {
    let home = home();
    open_only_to_us(&home)?;
    let mut stream = meet(&home)?;
    let keys = std::env::var_os("SSH_AUTH_SOCK").map(Into::into);
    writeln!(stream, "{}", serde_json::to_string(&Down::From { keys })?)?;
    let mut to = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to);
        let _ = to.shutdown(Shutdown::Write);
    });
    // Without a buffer that would keep the end of a line.
    let mut out = std::io::stdout().lock();
    writeln!(out, "{READY}")?;
    out.flush()?;
    let mut part = [0; 1 << 16];
    loop {
        let size = stream.read(&mut part)?;
        if size == 0 {
            return Ok(());
        }
        out.write_all(&part[..size])?;
        out.flush()?;
    }
}

/// A connection to a server that this version of the app can work with.
fn meet(home: &Path) -> Result<UnixStream> {
    let end = Instant::now() + PATIENCE;
    let mut started = false;
    let mut problem = anyhow::anyhow!("it did not start");
    while Instant::now() < end {
        let mut stream = match super::daemon::connect(home) {
            Ok(stream) => stream,
            Err(error) => {
                problem = error.into();
                if !std::mem::replace(&mut started, true) {
                    start(home)?;
                }
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
        };
        stream.set_read_timeout(Some(PATIENCE))?;
        // Byte by byte, as the rest is not for us.
        let mut line = Vec::new();
        let mut one = [0];
        while stream.read(&mut one)? > 0 && one != *b"\n" {
            line.push(one[0]);
        }
        let Ok(Up::Hello {
            version: its,
            protocol,
            needed,
        }) = serde_json::from_slice(&line)
        else {
            // It ends right now.
            std::thread::sleep(Duration::from_millis(30));
            continue;
        };
        if its == version() || needed && protocol == PROTOCOL {
            stream.set_read_timeout(None)?;
            return Ok(stream);
        }
        if needed {
            bail!(
                "An agent is at work there for another version of debil. Wait until it is done, or use that version."
            );
        }
        writeln!(stream, "{}", serde_json::to_string(&Down::Leave)?)?;
        let _ = BufReader::new(stream).lines().count();
        started = false;
    }
    let log = std::fs::read_to_string(home.join("log")).unwrap_or_default();
    let last = log.lines().rfind(|line| !line.trim().is_empty());
    match last {
        Some(last) => bail!("The server there did not start: {last}"),
        None => bail!("The server there did not start: {problem:#}"),
    }
}

/// Starts the server in a session of its own, so that it stays when ssh is gone.
fn start(home: &Path) -> Result<()> {
    let log = home.join("log");
    if log.metadata().is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(&log, home.join("log.old"));
    }
    let log = std::fs::File::options().append(true).create(true).open(log)?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("daemon")
        .current_dir(crate::config::home())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // SAFETY: setsid may be called between fork and exec.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command.spawn().context("the server there")?;
    Ok(())
}
