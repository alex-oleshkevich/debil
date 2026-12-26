//! The tests of rever for what was taken from there.

use super::FileDiff;
use super::drafts::*;
use super::nav::{NavLine, is_stop, nav_lines};
use debil_core::review::{Anchor, Draft, DraftId, LineRef, LineSide};
use gpui_kit::component::diff::{DiffFile, DiffLinePosition, DiffLineRange, DiffSide};
use std::sync::Arc;

const ONE_HUNK: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,9 +1,9 @@\n one\n-two\n+TWO\n three\n four\n five\n six\n seven\n-eight\n+EIGHT\n nine\n";
const NEW_FILE: &str =
    "diff --git a/n.rs b/n.rs\n--- a/n.rs\n+++ b/n.rs\n@@ -0,0 +1,2 @@\n+a\n+b\n";
const TWO_HUNKS: &str = "diff --git a/h.rs b/h.rs\n--- a/h.rs\n+++ b/h.rs\n@@ -1,2 +1,2 @@\n-x\n+X\n y\n@@ -10,2 +10,2 @@\n p\n-q\n+Q\n\\ No newline at end of file\n";

fn places(lines: &[NavLine]) -> Vec<(DiffSide, usize, u32)> {
    lines
        .iter()
        .map(|line| (line.position.side(), line.position.line(), line.new_line))
        .collect()
}

fn stops(lines: &[NavLine]) -> Vec<usize> {
    (0..lines.len()).filter(|&ix| is_stop(lines, ix)).collect()
}

fn gaps(lines: &[NavLine]) -> Vec<usize> {
    (0..lines.len())
        .filter(|&ix| lines[ix].gap_before)
        .collect()
}

const CONTEXT: usize = 3;
const P: &str = "@@ -1,12 +1,12 @@\n one\n-two\n+TWO\n three\n four\n five\n six\n seven\n eight\n nine\n ten\n eleven\n-twelve\n+TWELVE\n";
const P3: &str =
    "@@ -1,2 +1,2 @@\n-x\n+X\n y\n@@ -10,2 +10,2 @@\n p\n-q\n+Q\n\\ No newline at end of file\n";

fn lines(patch: &str) -> Vec<NavLine> {
    nav_lines(&"src/a.rs".into(), patch, Some(CONTEXT), 0)
}

fn modified(line: usize) -> DiffLinePosition {
    DiffLinePosition::new("src/a.rs", DiffSide::Modified, line)
}

fn original(line: usize) -> DiffLinePosition {
    DiffLinePosition::new("src/a.rs", DiffSide::Original, line)
}

fn range(side: DiffSide, start: usize, end: usize) -> DiffLineRange {
    DiffLineRange::new("src/a.rs", side, start, end)
}

fn new_ref(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn old_ref(line: u32) -> LineRef {
    LineRef {
        side: LineSide::Old,
        line,
    }
}

fn anchor(start: LineRef, end: LineRef) -> Anchor {
    Anchor::Line {
        path: "src/a.rs".into(),
        start,
        end,
    }
}

fn draft(id: u64, anchor: Anchor, quote: &str, body: &str) -> Draft {
    Draft {
        draft_id: DraftId(id),
        anchor,
        quote: quote.into(),
        body: body.into(),
    }
}

fn file(patch: &str) -> Arc<FileDiff> {
    let head = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n";
    let patch = format!("{head}{patch}");
    Arc::new(FileDiff {
        path: "src/a.rs".into(),
        added: 1,
        removed: 1,
        generated: false,
        print: 0,
        parsed: DiffFile::parse(&patch).unwrap(),
        patch: patch.into(),
    })
}

#[test]
fn lines_folds_and_stops_at_context_one() {
    use DiffSide::{Modified, Original};

    let lines = nav_lines(&"a.rs".into(), ONE_HUNK, Some(1), 2);

    assert_eq!(
        places(&lines),
        [
            (Modified, 1, 1),
            (Original, 2, 2),
            (Modified, 2, 2),
            (Modified, 3, 3),
            (Modified, 4, 4),
            (Modified, 5, 5),
            (Modified, 6, 6),
            (Modified, 7, 7),
            (Original, 8, 8),
            (Modified, 8, 8),
            (Modified, 9, 9),
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.old_line).collect::<Vec<_>>(),
        [
            Some(1),
            None,
            None,
            Some(3),
            Some(4),
            Some(5),
            Some(6),
            Some(7),
            None,
            None,
            Some(9)
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.shown).collect::<Vec<_>>(),
        [
            true, true, true, true, false, false, false, true, true, true, true
        ]
    );
    assert_eq!(stops(&lines), [1, 8]);
    assert_eq!(gaps(&lines), [7]);
}

#[test]
fn a_short_hidden_run_stays_shown() {
    let lines = nav_lines(&"a.rs".into(), ONE_HUNK, Some(2), 2);

    assert_eq!(lines.len(), 11);
    assert!(lines.iter().all(|line| line.shown));
    assert_eq!(stops(&lines), [1, 8]);
}

#[test]
fn full_context_folds_nothing() {
    let lines = nav_lines(&"a.rs".into(), ONE_HUNK, None, 2);

    assert_eq!(lines.len(), 11);
    assert!(lines.iter().all(|line| line.shown));
    assert_eq!(gaps(&lines), Vec::<usize>::new());
}

#[test]
fn an_added_file_is_one_stop() {
    let lines = nav_lines(&"n.rs".into(), NEW_FILE, Some(3), 2);

    assert_eq!(
        places(&lines),
        [(DiffSide::Modified, 1, 1), (DiffSide::Modified, 2, 2)]
    );
    assert_eq!(stops(&lines), [0]);
}

#[test]
fn a_second_hunk_starts_after_a_gap() {
    use DiffSide::{Modified, Original};

    let lines = nav_lines(&"h.rs".into(), TWO_HUNKS, Some(3), 2);

    assert_eq!(
        places(&lines),
        [
            (Original, 1, 1),
            (Modified, 1, 1),
            (Modified, 2, 2),
            (Modified, 10, 10),
            (Original, 11, 11),
            (Modified, 11, 11),
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.old_line).collect::<Vec<_>>(),
        [None, None, Some(2), Some(10), None, None]
    );
    assert_eq!(stops(&lines), [0, 4]);
    assert_eq!(gaps(&lines), [3]);
}

#[test]
fn text_without_a_hunk_has_no_lines() {
    assert!(nav_lines(&"x".into(), "not a patch", Some(3), 2).is_empty());
}

#[test]
fn an_empty_context_line_without_its_space_counts() {
    let lines = |third: &str| {
        let patch = ONE_HUNK.replace("\n three\n", &format!("\n{third}\n"));
        nav_lines(&"a.rs".into(), &patch, Some(1), 2)
    };

    assert_eq!(lines(""), lines(" "));
    assert_eq!(lines("").len(), 11);
}

#[test]
fn pick_takes_one_line_on_either_side() {
    let lines = lines(P);

    let added = pick(&lines, P, &range(DiffSide::Modified, 2, 2)).unwrap();
    let deleted = pick(&lines, P, &range(DiffSide::Original, 2, 2)).unwrap();
    let unchanged = pick(&lines, P, &range(DiffSide::Original, 3, 3)).unwrap();

    assert_eq!(added.anchor, anchor(new_ref(2), new_ref(2)));
    assert_eq!(added.quote, "+TWO");
    assert_eq!(deleted.anchor, anchor(old_ref(2), old_ref(2)));
    assert_eq!(deleted.quote, "-two");
    assert_eq!(unchanged.anchor, anchor(new_ref(3), new_ref(3)));
    assert_eq!(unchanged.quote, " three");
}

#[test]
fn pick_across_sides_keeps_every_line_between() {
    let to = range(DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified);

    let picked = pick(&lines(P), P, &to).unwrap();

    assert_eq!(picked.anchor, anchor(old_ref(2), new_ref(3)));
    assert_eq!(picked.quote, "-two\n+TWO\n three");
    assert_eq!(picked.end, modified(3));
}

#[test]
fn pick_of_new_lines_leaves_out_the_deleted_ones() {
    let lines = lines(P);

    let forward = pick(&lines, P, &range(DiffSide::Modified, 1, 3)).unwrap();
    let backward = pick(&lines, P, &range(DiffSide::Modified, 3, 1)).unwrap();

    assert_eq!(forward.anchor, anchor(new_ref(1), new_ref(3)));
    assert_eq!(forward.quote, " one\n+TWO\n three");
    assert_eq!(backward.anchor, anchor(new_ref(1), new_ref(3)));
    assert_eq!(backward.quote, " one\n+TWO\n three");
}

#[test]
fn pick_refuses_lines_outside_the_hunks() {
    let lines = lines(P);

    assert!(pick(&lines, P, &range(DiffSide::Modified, 6, 6)).is_none());
    assert!(pick(&lines, P, &range(DiffSide::Modified, 5, 9)).is_none());
    assert!(pick(&lines, P, &range(DiffSide::Modified, 40, 40)).is_none());
}

#[test]
fn pick_refuses_a_range_across_a_gap() {
    let lines = lines(P3);

    assert!(pick(&lines, P3, &range(DiffSide::Modified, 2, 10)).is_none());
}

#[test]
fn a_type_change_keeps_each_section_apart() {
    let patch = "diff --git a/l b/l\ndeleted file mode 120000\n--- a/l\n+++ /dev/null\n@@ -1 +0,0 @@\n-target\n\\ No newline at end of file\ndiff --git a/l b/l\nnew file mode 100644\n--- /dev/null\n+++ b/l\n@@ -0,0 +1,2 @@\n+one\n+two\n";
    let lines = nav_lines(&"l".into(), patch, Some(CONTEXT), 0);

    let added = pick(
        &lines,
        patch,
        &DiffLineRange::new("l", DiffSide::Modified, 2, 2),
    )
    .unwrap();
    let deleted = pick(
        &lines,
        patch,
        &DiffLineRange::new("l", DiffSide::Original, 1, 1),
    )
    .unwrap();

    assert_eq!(
        added.anchor,
        Anchor::Line {
            path: "l".into(),
            start: new_ref(2),
            end: new_ref(2),
        }
    );
    assert_eq!(added.quote, "+two");
    assert_eq!(
        deleted.anchor,
        Anchor::Line {
            path: "l".into(),
            start: old_ref(1),
            end: old_ref(1),
        }
    );
    assert_eq!(deleted.quote, "-target");
}

#[test]
fn pick_new_narrows_to_the_new_lines() {
    let lines = lines(P);
    let across = range(DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified);

    let narrowed = pick_new(&lines, P, &across).unwrap();

    assert_eq!(narrowed.anchor, anchor(new_ref(2), new_ref(3)));
    assert_eq!(narrowed.quote, "+TWO\n three");
    assert!(pick_new(&lines, P, &range(DiffSide::Original, 2, 2)).is_none());
}

#[test]
fn only_shown_lines_take_a_comment() {
    let lines = lines(P);

    assert!(can_comment(&lines, &modified(5)));
    assert!(!can_comment(&lines, &modified(6)));
    assert!(can_comment(&lines, &modified(9)));
    assert!(can_comment(&lines, &original(12)));
}

#[test]
fn suggestion_fence_is_longer_than_any_backtick_run() {
    assert_eq!(suggestion("+TWO\n three"), "```suggestion\nTWO\nthree\n```");
    assert_eq!(suggestion("+a```b"), "````suggestion\na```b\n````");
}

#[test]
fn segments_split_closed_suggestion_fences_only() {
    assert_eq!(
        segments("Why?\n\n```suggestion\nTWO\n```"),
        [
            Segment::Text("Why?".into()),
            Segment::Suggestion("TWO".into())
        ]
    );

    let open = "Why?\n\n```suggestion\nTWO";

    assert_eq!(segments(open), [Segment::Text(open.into())]);
}

#[test]
fn a_draft_is_placed_on_its_line_only_while_the_text_matches() {
    let mine = draft(1, anchor(new_ref(2), new_ref(2)), "+TWO", "Why?");
    let place = |files: &[Arc<FileDiff>]| {
        place_drafts(files, std::slice::from_ref(&mine))[0]
            .place
            .clone()
    };

    assert_eq!(place(&[file(P)]), Place::Line(modified(2)));
    assert_eq!(
        place(&[file("@@ -1,2 +1,2 @@\n one\n-two\n+Two\n")]),
        Place::File("src/a.rs".into())
    );
    assert_eq!(
        place(&[file("@@ -1,1 +1,3 @@\n one\n+new\n+TWO\n")]),
        Place::File("src/a.rs".into())
    );
    assert_eq!(place(&[]), Place::Gone);
}

#[test]
fn drafts_are_placed_in_the_order_of_the_diff() {
    let drafts = [
        draft(1, anchor(new_ref(12), new_ref(12)), "+TWELVE", "twelve"),
        draft(
            2,
            Anchor::Line {
                path: "gone.rs".into(),
                start: new_ref(1),
                end: new_ref(1),
            },
            "+x",
            "gone",
        ),
        draft(3, anchor(new_ref(2), new_ref(2)), "+TWO", "two"),
        draft(
            4,
            Anchor::File {
                path: "src/a.rs".into(),
            },
            "",
            "file",
        ),
    ];

    let placed = place_drafts(&[file(P)], &drafts);
    let bodies: Vec<String> = placed
        .iter()
        .map(|item| item.draft.body.to_string())
        .collect();

    assert_eq!(bodies, ["file", "two", "twelve", "gone"]);
}

#[test]
fn location_names_one_line_number_across_sides() {
    let file = Anchor::File {
        path: "src/a.rs".into(),
    };

    assert_eq!(location(&file), "src/a.rs");
    assert_eq!(location(&anchor(new_ref(2), new_ref(2))), "src/a.rs:2");
    assert_eq!(location(&anchor(new_ref(2), new_ref(3))), "src/a.rs:2-3");
    assert_eq!(location(&anchor(old_ref(2), new_ref(3))), "src/a.rs:3");
}

#[test]
fn an_empty_or_blank_suggestion_is_kept() {
    assert_eq!(
        segments("```suggestion\n```"),
        [Segment::Suggestion(String::new())]
    );
    assert_eq!(
        segments("```suggestion\n\nx\n```"),
        [Segment::Suggestion("\nx".into())]
    );
}
