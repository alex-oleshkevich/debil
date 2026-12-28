//! Finds files and text in a folder on any computer.

mod here;

use crate::calls::calls;
use anyhow::Result;
// Only for folders on this computer.
pub use here::grep_but;
use serde_json::Value;
use std::path::{Path, PathBuf};

calls! { here:
    /// True for files that `.gitignore` or `.devinignore` keep to the person, such as secrets.
    /// Their content is not sent to a model unless an agent reads them by itself.
    fn kept_back(root: &Path, file: &Path) -> bool, or |_| true;

    /// Files below a folder that git would not ignore, relative to it and sorted with folders
    /// first. The second value is true if there were more than `max`.
    fn files(root: &Path, max: usize) -> (Vec<PathBuf>, bool);

    /// Lines that match a pattern, with their files. `args` are those of the tool.
    fn grep(cwd: &Path, args: &Value) -> Result<String>;
}

/// Files of several folders: those of the first relative to it, the others with their full path.
pub fn files_in(folders: &[PathBuf], max: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        let list = files(folder, max.saturating_sub(found.len())).0.into_iter();
        if index == 0 {
            found.extend(list);
        } else {
            found.extend(list.map(|file| folder.join(file)));
        }
    }
    found
}
