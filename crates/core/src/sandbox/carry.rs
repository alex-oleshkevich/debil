//! Takes files to another file system, where they cannot be renamed to. Three steps, so that the
//! original is whole until the copy is known to be the same: [`copy`], [`compare`], [`remove`].
//!
//! A process that is still there may put links in place of what is copied. So everything is opened
//! as itself, and what is in a folder is reached through the open folder.

use anyhow::{Result, bail, ensure};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{File, Metadata, Permissions};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};

struct Held {
    /// Keeps `path` good.
    #[cfg(target_os = "linux")]
    _open: File,
    path: PathBuf,
    data: Metadata,
}

/// What is there itself, not followed if it is a link.
fn hold(path: &Path) -> Result<Held> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;
        let mut open = File::options();
        open.read(true);
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_PATH | libc::O_NOFOLLOW);
        let open = open.open(path)?;
        Ok(Held {
            path: format!("/proc/self/fd/{}", open.as_raw_fd()).into(),
            data: open.metadata()?,
            _open: open,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Held { path: path.into(), data: path.symlink_metadata()? })
    }
}

impl Held {
    /// Opens a file, also one that its owner may only run or write.
    fn read(&self) -> Result<File> {
        match File::open(&self.path) {
            #[cfg(unix)]
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                use std::os::unix::fs::PermissionsExt as _;
                let rights = self.data.permissions();
                std::fs::set_permissions(&self.path, Permissions::from_mode(rights.mode() | 0o400))?;
                let file = File::open(&self.path);
                std::fs::set_permissions(&self.path, rights)?;
                Ok(file?)
            }
            file => Ok(file?),
        }
    }

    fn names(&self) -> Result<BTreeSet<OsString>> {
        let mut names = BTreeSet::new();
        for entry in std::fs::read_dir(&self.path)? {
            names.insert(entry?.file_name());
        }
        Ok(names)
    }
}

/// `to` must not be there. What was copied before an error stays there.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    let held = hold(from)?;
    if held.data.is_symlink() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)?;
        #[cfg(not(unix))]
        bail!("it is a link");
    } else if held.data.is_dir() {
        std::fs::create_dir(to)?;
        let place = hold(to)?;
        ensure!(place.data.is_dir(), "the place of the copy was changed");
        for name in held.names()? {
            copy(&held.path.join(&name), &place.path.join(&name))?;
        }
    } else if held.data.is_file() {
        let mut out = File::options().write(true).create_new(true).open(to)?;
        std::io::copy(&mut held.read()?, &mut out)?;
        out.set_permissions(held.data.permissions())?;
    } else {
        bail!("it is no file, folder or link");
    }
    Ok(())
}

/// Fails unless both are the same.
pub fn compare(from: &Path, to: &Path) -> Result<()> {
    let (one, other) = (hold(from)?, hold(to)?);
    let same = one.data.file_type() == other.data.file_type()
        && if one.data.is_symlink() {
            std::fs::read_link(from)? == std::fs::read_link(to)?
        } else if one.data.is_dir() {
            let names = one.names()?;
            for name in &names {
                compare(&one.path.join(name), &other.path.join(name))?;
            }
            names == other.names()?
        } else {
            one.data.is_file() && same_bytes(one.read()?, other.read()?)?
        };
    ensure!(same, "it was changed while it was copied");
    Ok(())
}

fn same_bytes(one: File, other: File) -> Result<bool> {
    let (mut one, mut other) = (std::io::BufReader::new(one), std::io::BufReader::new(other));
    loop {
        let (a, b) = (one.fill_buf()?, other.fill_buf()?);
        let length = a.len().min(b.len());
        if a[..length] != b[..length] {
            return Ok(false);
        }
        if length == 0 {
            return Ok(a.is_empty() && b.is_empty());
        }
        one.consume(length);
        other.consume(length);
    }
}

/// Removes only what is in the copy as well. What came later stays, with the folders it is in.
pub fn remove(from: &Path, to: &Path) -> Result<()> {
    let copy = hold(to)?;
    if !copy.data.is_dir() {
        compare(from, to)?;
        return Ok(std::fs::remove_file(from)?);
    }
    let held = hold(from)?;
    ensure!(held.data.is_dir(), "it was changed after it was copied");
    for name in copy.names()? {
        remove(&held.path.join(&name), &copy.path.join(&name))?;
    }
    Ok(std::fs::remove_dir(from)?)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    #[test]
    fn a_folder_is_removed_only_when_its_copy_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        // Another file system, where there is one.
        let far = tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap();
        let (from, to) = (dir.path().join("from"), far.path().join("to"));
        std::fs::create_dir_all(from.join("a/b")).unwrap();
        std::fs::write(from.join("a/b/file"), vec![7u8; 100_000]).unwrap();
        std::fs::write(from.join("hook"), "run").unwrap();
        std::fs::set_permissions(from.join("hook"), Permissions::from_mode(0o111)).unwrap();
        std::fs::write(dir.path().join("mine"), "mine").unwrap();
        symlink("../mine", from.join("link")).unwrap();
        copy(&from, &to).unwrap();
        compare(&from, &to).unwrap();

        // What is not in the copy stays.
        std::fs::write(from.join("a/late"), "late").unwrap();
        assert!(compare(&from, &to).is_err());
        assert!(remove(&from, &to).is_err());
        assert_eq!(std::fs::read(from.join("a/late")).unwrap(), b"late");
        std::fs::remove_dir_all(&from).unwrap();

        assert_eq!(std::fs::read(to.join("a/b/file")).unwrap(), vec![7u8; 100_000]);
        assert_eq!(std::fs::read_link(to.join("link")).unwrap(), Path::new("../mine"));
        assert_eq!(to.join("hook").metadata().unwrap().permissions().mode() & 0o777, 0o111);
        assert_eq!(std::fs::read(dir.path().join("mine")).unwrap(), b"mine");

        copy(&to, &from).unwrap();
        remove(&to, &from).unwrap();
        assert!(!to.exists() && from.join("a/b/file").exists());
        // What cannot be copied is an error, and all of it is still there.
        let made = std::process::Command::new("mkfifo").arg(from.join("pipe")).status();
        assert!(made.unwrap().success());
        assert!(copy(&from, &to).is_err());
        assert!(from.join("pipe").exists() && from.join("a/b/file").exists());
    }
}
