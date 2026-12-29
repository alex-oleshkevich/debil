//! Looks through a folder on this computer. The table in `search` says what is asked for.

use crate::diff::display_path;
use crate::rules::resolve;
use crate::tools::{MAX_FILE, MAX_OUTPUT, filled};
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn kept_back(root: &Path, file: &Path) -> bool {
    let Ok(below) = file.strip_prefix(root) else {
        return true;
    };
    let mut folders: Vec<&Path> = below.ancestors().skip(1).collect();
    // A rule nearer to the file wins, so the last one that says anything counts.
    folders.reverse();
    let mut result = false;
    let mut look = |rules: ignore::gitignore::Gitignore| match rules
        .matched_path_or_any_parents(file, file.is_dir())
    {
        ignore::Match::Ignore(_) => result = true,
        ignore::Match::Whitelist(_) => result = false,
        ignore::Match::None => {}
    };
    // What the person ignores everywhere, and in this repository only for themselves.
    look(
        ignore::gitignore::GitignoreBuilder::new(root)
            .build_global()
            .0,
    );
    if let Some(list) = own_excludes(root) {
        let mut rules = ignore::gitignore::GitignoreBuilder::new(root);
        let _ = rules.add(list);
        rules.build().into_iter().for_each(&mut look);
    }
    for folder in folders {
        let folder = root.join(folder);
        for name in [
            ".gitignore",
            ".codeiumignore",
            ".windsurfignore",
            ".devinignore",
        ] {
            let list = folder.join(name);
            if !list.is_file() {
                continue;
            }
            let mut rules = ignore::gitignore::GitignoreBuilder::new(&folder);
            // A line that cannot be read does not make the others invalid.
            let _ = rules.add(list);
            rules.build().into_iter().for_each(&mut look);
        }
    }
    result
}

/// `.git/info/exclude` of the repository that starts in this folder.
fn own_excludes(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    // A worktree has a file there that names the real place.
    let store = match git.is_file() {
        true => crate::git::store(root)?,
        false => git,
    };
    Some(store.join("info/exclude")).filter(|list| list.is_file())
}

/// Goes through a folder without what the ignore files leave out, also where there is no git.
fn walker(root: &Path) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(root);
    walk.hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != ".jj");
    for name in [".codeiumignore", ".windsurfignore", ".devinignore"] {
        walk.add_custom_ignore_filename(name);
    }
    walk
}

pub fn files(root: &Path, max: usize) -> (Vec<PathBuf>, bool) {
    let walk = walker(root).build();
    let mut found = walk
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(Path::to_path_buf));
    let mut files: Vec<PathBuf> = found.by_ref().take(max).collect();
    files.sort();
    (files, found.next().is_some())
}

pub fn grep(cwd: &Path, args: &Value) -> Result<String> {
    grep_but(cwd, args, |_| false)
}

/// Looks for a pattern, without the files `skip` says to leave out. The answer says how many those are.
pub fn grep_but(cwd: &Path, args: &Value, skip: impl Fn(&Path) -> bool) -> Result<String> {
    let pattern = regex::Regex::new(filled(args, "pattern")?)?;
    let root = resolve(cwd, Path::new(args["path"].as_str().unwrap_or(".")));
    let mut walk = walker(&root);
    if let Some(glob) = args["glob"].as_str().filter(|g| !g.is_empty()) {
        walk.overrides(
            ignore::overrides::OverrideBuilder::new(&root)
                .add(glob)?
                .build()?,
        );
    }
    let base = resolve(cwd, cwd);
    let mut out = String::new();
    let mut hits = 0;
    let mut skipped = 0;
    for entry in walk.build().flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file())
            || entry.metadata().is_ok_and(|m| m.len() > MAX_FILE)
        {
            continue;
        }
        if skip(entry.path()) {
            skipped += 1;
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for (n, line) in text
            .lines()
            .enumerate()
            .filter(|(_, l)| pattern.is_match(l))
        {
            hits += 1;
            if hits > 200 || out.len() > MAX_OUTPUT {
                out.push_str("[more matches not shown]\n");
                return Ok(out);
            }
            let line: String = line.chars().take(300).collect();
            out.push_str(&format!(
                "{}:{}: {line}\n",
                display_path(&entry.path().display().to_string(), &base),
                n + 1
            ));
        }
    }
    if out.is_empty() {
        out.push_str("[no matches]");
    }
    if skipped > 0 {
        out.push_str(&format!(
            "\n[{skipped} files were not searched, because the user wants to be asked about them or \
             forbids it. Give the path of one to ask]"
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ignored_files_are_kept_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("app/vendor")).unwrap();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(root.join(".devinignore"), "*.pem\nvendor/\n").unwrap();
        std::fs::write(root.join(".windsurfignore"), "*.key\n").unwrap();
        std::fs::write(root.join("app/.gitignore"), "!keep.log\n").unwrap();
        let kept = |path: &str| kept_back(root, &root.join(path));
        assert!(kept("a.log") && kept("a.key") && kept("app/key.pem") && kept("app/vendor/x.rs"));
        assert!(!kept("app/main.rs") && !kept("app/keep.log"));
        assert!(kept_back(&root.join("app"), &root.join("a.rs")), "outside");
    }

    #[test]
    fn what_only_this_person_ignores_is_kept_back() {
        let dir = crate::git::tests::repo();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "/notes.txt\n").unwrap();
        assert!(kept_back(root, &root.join("notes.txt")));
        assert!(!kept_back(root, &root.join("app/notes.txt")));
        std::fs::write(root.join("a.txt"), "").unwrap();
        crate::git::commit_all(root, "first").unwrap();
        let trees = tempfile::tempdir().unwrap();
        let tree = crate::git::create_worktree(root, trees.path(), "a").unwrap();
        assert!(kept_back(&tree.path, &tree.path.join("notes.txt")));
    }

    #[test]
    fn ignore_files_count_without_git_and_for_searching() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            (".gitignore", "a.log"),
            (".devinignore", "b.pem"),
            ("a.log", "word"),
            ("b.pem", "word"),
            ("c.rs", "word"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let found = files(dir.path(), 100).0;
        let wanted = [".devinignore", ".gitignore", "c.rs"].map(PathBuf::from);
        assert_eq!(found, wanted);
        let hits = grep(dir.path(), &json!({ "pattern": "word" })).unwrap();
        assert_eq!(hits, "c.rs:1: word\n");
    }

    #[test]
    fn files_leave_out_what_git_ignores() {
        let dir = crate::git::tests::repo();
        std::fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target/x"), "").unwrap();
        let (files, more) = files(dir.path(), 100);
        assert!(files.contains(&PathBuf::from(".gitignore")) && !more);
        assert!(
            !files
                .iter()
                .any(|f| f.starts_with("target") || f.starts_with(".git/"))
        );
        assert!(super::files(dir.path(), 0).1);
    }
}
