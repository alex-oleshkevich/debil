//! Unified diffs in the `git diff` layout, which the UI's diff view parses.

use std::ops::Range;
use std::path::Path;

/// `old: None` means the file is new, `new: None` that it was deleted.
pub fn file_diff(path: &str, old: Option<&str>, new: Option<&str>) -> String {
    let (before, after) = (old.unwrap_or(""), new.unwrap_or(""));
    if old.is_some() == new.is_some() && before == after {
        return String::new();
    }
    let path = path.trim_start_matches('/');
    let mut out = format!("diff --git a/{path} b/{path}\n");
    if old.is_none() {
        out.push_str("new file mode 100644\n");
    }
    if new.is_none() {
        out.push_str("deleted file mode 100644\n");
    }
    let from = if old.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let to = if new.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let diff = similar::TextDiff::from_lines(before, after);
    out.push_str(
        &diff
            .unified_diff()
            .context_radius(3)
            .header(&from, &to)
            .to_string(),
    );
    out
}

/// Added and removed line counts of a unified diff.
pub fn stats(diff: &str) -> (usize, usize) {
    let (mut added, mut removed) = (0, 0);
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk && line.starts_with('+') {
            added += 1;
        } else if in_hunk && line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

/// One `(path, diff)` per file of a multi-file diff.
pub fn split_files(diff: &str) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if let Some(names) = line.strip_prefix("diff --git ") {
            let path = names
                .trim_end()
                .rsplit_once(" b/")
                .map(|(_, p)| p)
                .unwrap_or(names.trim_end());
            files.push((path.trim_end_matches('"').to_owned(), String::new()));
        }
        if let Some(file) = files.last_mut() {
            file.1.push_str(line);
        }
    }
    files
}

/// Rows of the new file, counted from 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub added: Vec<usize>,
    /// The rows after lines that were removed without others in their place.
    pub gone: Vec<usize>,
}

/// Where the diff of one file changed something.
pub fn rows(diff: &str) -> Rows {
    let mut rows = Rows::default();
    let (mut row, mut added, mut gone) = (0, 0, 0);
    let mut inside = false;
    for line in diff.lines().chain(["@@"]) {
        if (added, gone) != (0, 0) && !line.starts_with(['+', '-', '\\']) {
            if added == 0 {
                // Nothing follows at the end of the file.
                let last = line.starts_with("@@");
                rows.gone.push(if last { row.max(1) - 1 } else { row });
            }
            rows.added.extend(row - added..row);
            (added, gone) = (0, 0);
        }
        if let Some((_, range)) = line.split_once(" +").filter(|_| line.starts_with("@@")) {
            let range = range.split(' ').next().unwrap_or_default();
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            // An empty side is numbered by the line before it.
            row = start.parse().unwrap_or(1) - usize::from(count != "0");
            inside = true;
        } else if inside {
            match line.chars().next() {
                Some('+') => (row, added) = (row + 1, added + 1),
                Some('-') => gone += 1,
                Some('\\') => {}
                _ => row += 1,
            }
        }
    }
    rows
}

/// One run of added and removed lines, which can be taken or put back on its own.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Part {
    /// First line of the run: its number, and whether it is one that was removed.
    pub line: usize,
    pub removed: bool,
    /// Taken back with `git apply -R` in a file that has all the other changes.
    pub undo: String,
    /// Applied to a file that has none of the other changes. `None` for a renamed file.
    pub take: Option<String>,
}

/// Lines of one file's diff with a text in them, and whether each is one that was removed.
pub fn lines_with(diff: &str, what: &str) -> Vec<(bool, usize)> {
    let (mut old, mut new) = (0, 0);
    let mut found = Vec::new();
    let body = diff.lines().skip_while(|line| !line.starts_with("@@"));
    for line in body {
        if line.starts_with("@@") {
            let start = |sign: char| {
                let number = line.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            (old, new) = (start('-'), start('+'));
            continue;
        }
        let Some((sign, text)) = line.split_at_checked(1) else {
            continue;
        };
        if sign == "\\" {
            continue;
        }
        let removed = sign == "-";
        if !crate::tools::find_text(text, what).is_empty() {
            found.push((removed, if removed { old } else { new }));
        }
        old += usize::from(sign != "+");
        new += usize::from(!removed);
    }
    found
}

/// The parts of one file's diff, as `split_files` gives it. A file that is new, deleted
/// or not text has none: it can only be taken or put back as a whole.
pub fn parts(diff: &str) -> Vec<Part> {
    // A line keeps the "no newline at the end" note that follows it.
    let mut lines: Vec<String> = Vec::new();
    for line in diff.split_inclusive('\n') {
        match lines.last_mut() {
            Some(last) if line.starts_with('\\') => last.push_str(line),
            _ => lines.push(line.to_owned()),
        }
    }
    let header = lines.iter().take_while(|l| !l.starts_with("@@"));
    let header: Vec<&str> = header.map(String::as_str).collect();
    let find = |start: &str| header.iter().copied().find(|l| l.starts_with(start));
    let (Some(from), Some(to)) = (find("--- "), find("+++ ")) else {
        return Vec::new();
    };
    if find("new file").is_some() || find("deleted file").is_some() {
        return Vec::new();
    }
    let renamed = find("rename from").is_some();
    let same = to.replacen("+++ ", "--- ", 1).replacen("b/", "a/", 1);
    let mut parts = Vec::new();
    let (mut old, mut new) = (0, 0);
    let mut at = header.len();
    while at < lines.len() {
        let line = &lines[at];
        if line.starts_with("@@") {
            let start = |sign: char| -> usize {
                let number = line.split_once(sign).map_or("", |(_, rest)| rest);
                let end = number.find(|c: char| !c.is_ascii_digit());
                number[..end.unwrap_or(number.len())].parse().unwrap_or(1)
            };
            // An empty side is numbered by the line before it.
            let empty = |sign: char| {
                let range = line.split_once(sign).map_or("", |(_, rest)| rest);
                range.split(' ').next().unwrap_or("").ends_with(",0")
            };
            old = start('-') + usize::from(empty('-'));
            new = start('+') + usize::from(empty('+'));
            at += 1;
            continue;
        }
        let changed = |l: &String| l.starts_with(['+', '-']);
        if !changed(line) {
            (old, new, at) = (old + 1, new + 1, at + 1);
            continue;
        }
        let end = at + lines[at..].iter().take_while(|l| changed(l)).count();
        let run = &lines[at..end];
        // Lines around the run as they are on one side of the diff.
        let patch = |side: char, from: &str| {
            let skip = if side == '+' { '-' } else { '+' };
            let around = |l: &&String| !l.starts_with(skip);
            let as_context = |l: &String| format!(" {}", &l[1..]);
            let hunk = |l: &&String| !l.starts_with("@@");
            let mut before: Vec<String> = lines[header.len()..at]
                .iter()
                .rev()
                .take_while(hunk)
                .filter(around)
                .take(3)
                .map(as_context)
                .collect();
            before.reverse();
            let after: Vec<String> = lines[end..]
                .iter()
                .take_while(hunk)
                .filter(around)
                .take(3)
                .map(as_context)
                .collect();
            let context = before.len() + after.len();
            let count = |sign: char| run.iter().filter(|l| l.starts_with(sign)).count() + context;
            let first = if side == '+' { new } else { old } - before.len();
            let range = |sign: char| {
                let count = count(sign);
                format!("{},{count}", first - usize::from(count == 0))
            };
            format!(
                "{from}{to}@@ -{} +{} @@\n{}{}{}",
                range('-'),
                range('+'),
                before.concat(),
                run.concat(),
                after.concat()
            )
        };
        let removed = line.starts_with('-');
        parts.push(Part {
            line: if removed { old } else { new },
            removed,
            undo: patch('+', &same),
            take: (!renamed).then(|| patch('-', from)),
        });
        old += run.iter().filter(|l| l.starts_with('-')).count();
        new += run.iter().filter(|l| l.starts_with('+')).count();
        at = end;
    }
    parts
}

/// Lines that differ: those of the old text, and those of the new one in their place.
pub fn changed_lines(old: &str, new: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let diff = similar::TextDiff::from_lines(old, new);
    let changes = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal);
    changes.map(|op| (op.old_range(), op.new_range())).collect()
}

/// Where a piece of a text is after the text was edited. `None` if the edit goes over one of
/// its ends.
pub fn moved(piece: &Range<usize>, before: &str, after: &str) -> Option<Range<usize>> {
    let same = |a: &(u8, u8)| a.0 == a.1;
    let start = before.bytes().zip(after.bytes()).take_while(same).count();
    let room = before.len().min(after.len()) - start;
    let ends = before.bytes().rev().zip(after.bytes().rev());
    let end = before.len() - ends.take(room).take_while(same).count();
    let shift = |at: usize| at + after.len() - before.len();
    if start >= piece.end {
        Some(piece.clone())
    } else if end <= piece.start {
        Some(shift(piece.start)..shift(piece.end))
    } else if start >= piece.start && end <= piece.end {
        Some(piece.start..shift(piece.end))
    } else {
        None
    }
}

/// Path as shown to people: relative to the workspace when it is inside.
pub fn display_path(path: &str, cwd: &Path) -> String {
    Path::new(path)
        .strip_prefix(cwd)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_a_diff_are_found() {
        let diff = "diff --git a/find b/find\n--- a/find\n+++ b/find\n@@ -3,3 +5,3 @@ find\n keep\n\
                    -Find me\n+find you\n last find\n\\ No newline at end of file\n@@ -20 +30 @@\n-x\n+FIND\n";
        let found = [(true, 4), (false, 6), (false, 7), (false, 30)];
        assert_eq!(lines_with(diff, "find"), found);
    }

    #[test]
    fn changed_lines_are_paired() {
        let pairs = changed_lines("a\nb\nc\n", "a\nx\ny\nc\nd\n");
        assert_eq!(pairs, [(1..2, 1..3), (3..3, 4..5)]);
        assert_eq!(changed_lines("a\nb\n", "b\n"), [(0..1, 0..0)]);
    }

    #[test]
    fn a_piece_stays_with_its_text() {
        let text = "one two three";
        let at = |after: &str| moved(&(4..7), text, after).map(|r| after[r].to_owned());
        assert_eq!(at("zero one two three"), Some("two".into()));
        assert_eq!(at("one two three four"), Some("two".into()));
        assert_eq!(at("one twenty two three"), Some("twenty two".into()));
        assert_eq!(at("one tw three"), Some("tw".into()));
        assert_eq!(at("on three"), None);
    }

    #[test]
    fn changed_rows_are_those_of_the_new_file() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
        let of = |new: &str| {
            let Rows { added, gone } = rows(&file_diff("a", Some(old), Some(new)));
            (added, gone)
        };
        assert_eq!(
            of("a\nB\nB2\nd\ne\nf\ng\nh\ni\nj\nk\nl\n"),
            (vec![1, 2, 11], vec![])
        );
        assert_eq!(of("a\nd\ne\nf\ng\nh\ni\nj\nk\n"), (vec![], vec![1]));
        assert_eq!(of("a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n"), (vec![], vec![9]));
        let new = rows(&file_diff("a", None, Some("one\ntwo")));
        assert_eq!((new.added, new.gone), (vec![0, 1], vec![]));
        assert_eq!(rows(&file_diff("a", Some("one\n"), Some(""))).gone, [0]);
    }

    #[test]
    fn new_changed_deleted_and_equal() {
        let new = file_diff("a.txt", None, Some("one\ntwo\n"));
        assert!(
            new.contains("new file mode") && new.contains("--- /dev/null") && new.contains("+two")
        );
        assert_eq!(stats(&new), (2, 0));
        let changed = file_diff("a.txt", Some("one\n--- x\n"), Some("one\nthree\n"));
        assert_eq!(stats(&changed), (1, 1));
        assert!(file_diff("a.txt", Some("one\n"), None).contains("+++ /dev/null"));
        assert_eq!(file_diff("a.txt", Some("x"), Some("x")), "");
    }
}
