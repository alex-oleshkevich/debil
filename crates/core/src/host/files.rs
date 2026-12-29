//! Files on this computer, for the table in `host`.

use crate::calls::Bytes;
use crate::config::home;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

pub fn folder(path: &Path) -> Result<bool> {
    Ok(path.is_dir())
}

pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

pub fn are_files(paths: &[PathBuf]) -> Vec<bool> {
    paths.iter().map(|path| path.is_file()).collect()
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

pub fn canonicalize(path: &Path) -> Result<PathBuf> {
    let below = path.strip_prefix("/~").ok();
    let below = below.filter(|_| crate::serve::is_away()).map(|rest| home().join(rest));
    Ok(below.as_deref().unwrap_or(path).canonicalize()?)
}

pub fn content(path: &Path) -> Result<Bytes> {
    Ok(Bytes(std::fs::read(path)?))
}

pub fn put(path: &Path, content: &Bytes) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(std::fs::write(path, &content.0)?)
}

pub fn size(path: &Path) -> Result<u64> {
    Ok(path.metadata()?.len())
}

pub fn create(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::File::create_new(path)?;
    Ok(())
}

pub fn create_dir(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(std::fs::create_dir(path)?)
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // On disks that take `A` and `a` for the same name, the other one is this file.
    let same = || Ok::<_, std::io::Error>(from.canonicalize()? == to.canonicalize()?);
    if to.symlink_metadata().is_ok() && !same().unwrap_or(false) {
        bail!("{} already exists", to.display());
    }
    Ok(std::fs::rename(from, to)?)
}

pub fn remove(path: &Path) -> Result<()> {
    match path.symlink_metadata()?.is_dir() {
        true => std::fs::remove_dir_all(path)?,
        false => std::fs::remove_file(path)?,
    }
    Ok(())
}

pub fn stamp(path: &Path) -> Result<(u64, u64)> {
    let about = path.metadata()?;
    let since = about.modified()?.duration_since(std::time::UNIX_EPOCH);
    Ok((since.unwrap_or_default().as_nanos() as u64, about.len()))
}

pub fn folders(path: &Path) -> Result<Vec<String>> {
    let entries = std::fs::read_dir(path)?.flatten();
    let mut names: Vec<String> = entries
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase()));
    Ok(names)
}
