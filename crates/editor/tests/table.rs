//! Columns, which change what is shown but not the text.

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
