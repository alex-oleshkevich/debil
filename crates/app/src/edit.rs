//! Where lines are after somebody typed something.

use debil_core::diff::changed_lines;
use std::ops::Range;

/// What is different between two texts, as one run of lines.
pub struct Edit {
    /// The row where it begins, from 0.
    first: usize,
    gone: usize,
    came: usize,
    /// It begins where a line does.
    whole: bool,
    /// Something in the first line itself is different, and no line is gone.
    changed: bool,
    /// What differs inside the run, counted from its first line.
    parts: Vec<(Range<usize>, Range<usize>)>,
}

impl Edit {
    pub fn between(old: &str, new: &str) -> Self {
        let same = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b);
        let mut front = same.count();
        while !old.is_char_boundary(front) || !new.is_char_boundary(front) {
            front -= 1;
        }
        let (rest_old, rest_new) = (&old[front..], &new[front..]);
        let same = rest_old.bytes().rev().zip(rest_new.bytes().rev());
        let mut back = same.take_while(|(a, b)| a == b).count();
        while !rest_old.is_char_boundary(rest_old.len() - back)
            || !rest_new.is_char_boundary(rest_new.len() - back)
        {
            back -= 1;
        }
        let gone = rest_old[..rest_old.len() - back].matches('\n').count();
        let came = rest_new[..rest_new.len() - back].matches('\n').count();
        let start = old[..front].rfind('\n').map_or(0, |at| at + 1);
        let parts = match gone > 0 && came > 0 {
            true => changed_lines(&old[start..old.len() - back], &new[start..new.len() - back]),
            false => Vec::new(),
        };
        Self {
            first: old[..front].matches('\n').count(),
            gone,
            came,
            whole: front == 0 || old[..front].ends_with('\n'),
            changed: gone == 0 && rest_old.len() > back,
            parts,
        }
    }

    /// Where a line, from 1, is now. `None` if it was deleted.
    pub fn line(&self, line: u32) -> Option<u32> {
        let row = (line as usize).saturating_sub(1);
        let first = self.first;
        let row = if row < first || (row == first && (!self.whole || self.changed)) {
            row
        } else if row >= first + self.gone {
            // Also the first line, if new ones were put in front of it.
            row + self.came - self.gone
        } else {
            first + self.inside(row - first)?
        };
        Some(row as u32 + 1)
    }

    fn inside(&self, row: usize) -> Option<usize> {
        let part = self.parts.iter().rfind(|(old, _)| old.start <= row);
        let Some((old, new)) = part else {
            return (!self.parts.is_empty()).then_some(row);
        };
        if row >= old.end {
            return Some(row - old.end + new.end);
        }
        // Rewritten: the same line counted from where that begins.
        Some(new.start + row - old.start).filter(|row| *row < new.end)
    }
}

#[cfg(test)]
mod tests {
    use super::Edit;

    fn moved(line: u32, old: &str, new: &str) -> Option<u32> {
        Edit::between(old, new).line(line)
    }

    #[::core::prelude::v1::test]
    fn a_point_moves_with_its_line() {
        let old = "a\nb\nc\nd\n";
        // Something new above, on the line, and below.
        assert_eq!(moved(2, old, "x\na\nb\nc\nd\n"), Some(3));
        assert_eq!(moved(2, old, "a\nx\ny\nb\nc\nd\n"), Some(4));
        assert_eq!(moved(2, old, "a\nbb\nc\nd\n"), Some(2));
        assert_eq!(moved(2, old, "a\nb\nx\nc\nd\n"), Some(2));
        assert_eq!(moved(2, old, "a\nb;\nx\nc\nd\n"), Some(2));
        // Lines above are gone, the line itself, and one below.
        assert_eq!(moved(3, old, "c\nd\n"), Some(1));
        assert_eq!(moved(2, old, "a\nc\nd\n"), None);
        assert_eq!(moved(2, old, "a\nb\nd\n"), Some(2));
        // The first and the last one.
        assert_eq!(moved(1, old, "\na\nb\nc\nd\n"), Some(2));
        assert_eq!(moved(4, old, "a\nb\nc\nd"), Some(4));
        assert_eq!(moved(4, old, ""), None);
    }

    #[::core::prelude::v1::test]
    fn a_rewritten_text_keeps_what_it_can() {
        let old = "fn a(){\nx();\ny();\n}\n";
        let new = "fn a() {\n    x();\n    y();\n}\n";
        assert_eq!(moved(3, old, new), Some(3));
        // Between two changed places it is still the same line.
        let old = "a\n0\nb\nc\n0\nd\n";
        let new = "a\n1\n2\nb\nc\n5\nd\n";
        assert_eq!(moved(3, old, new), Some(4));
        assert_eq!(moved(5, old, new), Some(6));
        assert_eq!(moved(6, old, new), Some(7));
        // Letters of several bytes that share their first one.
        assert_eq!(moved(2, "é\nb", "è\nx\nb"), Some(3));
        assert_eq!(moved(1, "é\nb", "è\nx\nb"), Some(1));
        assert_eq!(moved(2, "aé\nb", "aè\nb"), Some(2));
    }
}
