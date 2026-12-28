//! Columns and hidden lines, which change what is shown but not the text.

mod common;

use common::Test;
use remex_editor::layout::Columns;
use remex_editor::{App, Region, ViewId};
use std::ops::Range;

fn columns(widths: &[f32], right: &[usize], plain: Vec<(Range<usize>, usize)>) -> Option<Columns> {
    Some(Columns {
        separator: b',',
        quote: Some(b'"'),
        widths: widths.to_vec(),
        right: right.to_vec(),
        gap: 1.0,
        plain,
    })
}

/// What is on the screen, with a dot where a cell was moved away from the text
/// before it.
fn screen(app: &App, v: ViewId) -> Vec<String> {
    let (view, rope) = (app.view(v), app.rope(v));
    let row = |row| {
        let (line, sub) = view.line_at_row(row);
        let (l, sub) = view.layout(&rope, line, sub);
        let mut out = String::new();
        for g in l.row_glyphs(sub) {
            let at = (g.x / 10.0).round() as usize;
            while out.chars().map(|c| if remex_editor::layout::is_wide(c) { 2 } else { 1 }).sum::<usize>()
                < at
            {
                out.push('.');
            }
            out += &rope.text(g.at..g.at + g.len);
        }
        out
    };
    (0..view.row_count()).map(row).collect()
}

#[test]
fn cells_below_each_other() {
    let mut t = Test::new("columns");
    let v = t.open("CSV", "id,name,n\n1,\"a,\"\"b\",22\n,漢字,3\n100000,x,4,5\n7\n");
    t.app.view_mut(v).set_columns(columns(&[3.0, 7.0, 2.0], &[2], vec![]));
    assert_eq!(
        screen(&t.app, v),
        [
            "id,..name,.....n",
            "1,...\"a,\"\"b\",.22",
            ",....漢字,.....3",
            // Too wide, but what follows is in its column again.
            "100000,.x,.....4,.5",
            "7",
            "",
        ]
    );
    // A caret goes straight up and down, and clicks hit the right cell.
    t.app.select(v, vec![Region::caret(3)]);
    t.keys("down");
    assert_eq!(t.shown().lines().nth(1).unwrap(), "1,|\"a,\"\"b\",22");
    let rope = t.app.rope(v);
    let hit = |x: f32| t.app.view(v).hit(&rope, x, 0.0);
    assert_eq!([5.0, 34.0, 36.0, 52.0].map(hit), [1, 2, 3, 3]);
    // It stays right while typing, without anyone's help.
    t.keys("right");
    t.type_("12");
    assert_eq!(screen(&t.app, v)[1], "1,...\"12a,\"\"b\",.22");
    t.app.view_mut(v).set_columns(None);
    assert_eq!(screen(&t.app, v)[0], "id,name,n");
}

#[test]
fn cells_of_several_lines_and_tabs() {
    let mut t = Test::new("columns-lines");
    let text = "# a,b\nid,note,z\n1,\"x\ny,\"\"\",2\n";
    let v = t.open("CSV", text);
    let at = |s: &str| text.find(s).unwrap();
    let plain = vec![(0..5, 0), (at("\"x")..at(",2"), 1)];
    t.app.view_mut(v).set_columns(columns(&[3.0, 4.0, 1.0], &[], plain));
    let shown = ["# a,b", "id,..note,.z", "1,...\"x", ".....y,\"\"\",.2", ""];
    assert_eq!(screen(&t.app, v), shown);
    // The plain text moves along with changes.
    t.app.select(v, vec![Region::caret(0)]);
    t.keys("enter");
    assert_eq!(screen(&t.app, v)[1..], shown);
    let v = t.open("CSV", "a\tb\nlonger\tc\n");
    let tabs = Columns { separator: b'\t', quote: None, ..columns(&[6.0], &[], vec![]).unwrap() };
    t.app.view_mut(v).set_columns(Some(tabs));
    let x = |line: usize| t.app.view(v).locate(&t.app.rope(v), [2, 11][line]).1;
    assert_eq!([x(0), x(1)], [80.0, 80.0]);
}

const LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix\n";

/// Hides lines by their numbers.
fn hide(t: &mut Test, v: ViewId, lines: &[usize]) {
    let rope = t.app.rope(v);
    let ranges: Vec<_> = lines.iter().map(|l| rope.line_range(*l)).collect();
    t.app.view_mut(v).hide_lines(&rope, ranges);
}

#[test]
fn hidden_lines() {
    let mut t = Test::new("hide");
    let v = t.open("", LINES);
    hide(&mut t, v, &[0, 2, 3, 5]);
    assert_eq!(screen(&t.app, v), ["two", "five", ""]);
    // Cursors go past them, in all directions.
    t.app.select(v, vec![Region::caret(4)]);
    t.keys("down");
    t.expect(&LINES.replace("five", "|five"));
    t.keys("left");
    t.expect(&LINES.replace("two", "two|"));
    t.keys("right");
    t.expect(&LINES.replace("five", "|five"));
    t.keys("up up up");
    t.expect(&LINES.replace("two", "|two"));
    // Who goes there on purpose sees the line.
    t.app.select(v, vec![Region::caret(9)]);
    assert_eq!(screen(&t.app, v), ["two", "three", "five", ""]);
    // Folds and hidden lines get along.
    let rope = t.app.rope(v);
    t.app.view_mut(v).fold(&rope, [13..23, 15..16]);
    assert_eq!(t.app.view(v).row_count(), 3);
    hide(&mut t, v, &[2]);
    assert_eq!(screen(&t.app, v), ["one", "two", "four", "five", "six", ""]);
    // At least one line stays, also without a line break at the end.
    let v = t.open("", "a\nb");
    hide(&mut t, v, &[0, 1]);
    assert_eq!(screen(&t.app, v), ["a"]);
    t.app.select(v, vec![Region::caret(0)]);
    t.keys("down");
    t.expect("a|\nb");
    hide(&mut t, v, &[]);
    assert_eq!(screen(&t.app, v), ["a", "b"]);
}

#[test]
fn commands_leave_hidden_lines_alone() {
    let mut t = Test::new("hide-edit");
    let v = t.open("", LINES);
    hide(&mut t, v, &[2, 3]);
    let shown = ["one", "two", "five", "six", ""];
    // A selection across them is copied without them, and not replaced.
    t.app.select(v, vec![Region::new(0, 21)]);
    t.run("copy", "");
    assert_eq!(t.app.platform.clipboard().unwrap(), "one\ntwo\nfi");
    for keys in ["backspace", "x", "enter"] {
        t.keys(keys);
    }
    t.run("cut", "");
    t.run("upper_case", "");
    assert_eq!(t.app.text(v), LINES);
    // Nor are they joined with others.
    t.app.select(v, vec![Region::caret(7)]);
    t.run("right_delete", "");
    t.run("join_lines", "");
    t.app.select(v, vec![Region::caret(19)]);
    t.run("left_delete", "");
    assert_eq!(t.app.text(v), LINES);
    assert_eq!(screen(&t.app, v), shown);
    // Everything else works: other edits, whole lines, and new ones.
    t.type_("5");
    t.app.select(v, vec![Region::caret(7)]);
    t.type_("2\nnew");
    assert_eq!(screen(&t.app, v), ["one", "two2", "new", "5five", "six", ""]);
    assert_eq!(t.app.text(v), "one\ntwo2\nnew\nthree\nfour\n5five\nsix\n");
    t.app.select(v, vec![Region::caret(10)]);
    t.run("cut", "");
    assert_eq!(t.app.text(v), "one\ntwo2\nthree\nfour\n5five\nsix\n");
    while t.app.undo(v, false) && t.app.text(v) != LINES {}
    assert_eq!(screen(&t.app, v), shown);
    // Only what is shown is found and replaced.
    t.app.find.pattern = "o".into();
    t.app.find.replacement = "0".into();
    t.run("replace_all", "");
    assert_eq!(t.app.text(v), "0ne\ntw0\nthree\nfour\nfive\nsix\n");
    t.app.select(v, vec![Region::new(0, 21)]);
    t.run("split_selection_into_lines", "");
    assert_eq!(t.shown(), "«0ne»\n«tw0»\nthree\nfour\n«fi»ve\nsix\n");
}

/// Hidden lines are whole lines after any change, and the rows are right.
#[test]
fn hidden_lines_after_random_changes() {
    let mut t = Test::new("hide-random");
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for _ in 0..300 {
        let v = t.open("", LINES);
        let lines: Vec<usize> = (0..7).filter(|_| random(2) == 0).collect();
        hide(&mut t, v, &lines);
        for _ in 0..6 {
            let len = t.app.rope(v).len();
            let (a, b) = (random(len + 1), random(len + 1));
            let range = a.min(b)..a.max(b).min(a.min(b) + 9);
            let text = ["", "\n", "x", "x\ny\n", "\nz"][random(5)];
            t.app.edit_all(v, &[(range, text.as_bytes().to_vec())]);
            let (rope, view) = (t.app.rope(v), t.app.view(v));
            let hidden = view.hidden_lines().to_vec();
            let is_hidden = |l: &usize| {
                let start = rope.line_to_byte(*l);
                hidden.iter().any(|h| h.contains(&start))
            };
            let shown: Vec<_> = (0..rope.line_count()).filter(|l| !is_hidden(l)).collect();
            let rows: Vec<_> = (0..view.row_count()).map(|r| view.line_at_row(r).0).collect();
            assert_eq!(rows, shown, "{:?} {hidden:?}", t.app.text(v));
            assert!(!rows.is_empty());
            assert!(hidden.iter().all(|h| h.end == rope.len() || rope.line_start(h.end) == h.end));
        }
    }
}
