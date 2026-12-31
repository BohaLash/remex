//! Many changes at once, which take a shorter way than single ones.

mod common;

use common::Test;
use remex_config::Value;
use remex_editor::{Region, ViewId};

#[test]
fn many_changes_at_once() {
    let mut t = Test::new("many-changes");
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let text = "if a: # some\n    \"é\"\n\nx = 12 # long enough to wrap when it is wide\n".repeat(300);
    for step in [3, 40, 3000] {
        for syntax in ["Python", "CSV"] {
            let v = t.open(syntax, &text);
            let (mut changes, mut after, mut last) = (vec![], String::new(), 0);
            loop {
                let mut start = last + random(step);
                let mut end = start + random(step.min(60));
                while !text.is_char_boundary(start.min(text.len())) {
                    start += 1;
                }
                while !text.is_char_boundary(end.min(text.len())) || end < start {
                    end += 1;
                }
                if end > text.len() {
                    break;
                }
                let new = ["", "\n", "x", "\"\n\"y\n\n", " # é"][random(5)];
                after = after + &text[last..start] + new;
                changes.push((start..end, new.as_bytes().to_vec()));
                last = end;
            }
            after += &text[last..];
            t.app.step(v, "", &Value::Null, |app| !app.edit(v, &changes).is_empty());
            // The same as if it had been there from the start.
            let mut same = |t: &mut Test, text: &str| {
                assert!(t.app.text(v) == text);
                let new = t.open(syntax, text);
                let rows = |v| {
                    (0..t.app.rope(v).line_count()).map(|l| t.app.view(v).first_row(l)).collect::<Vec<_>>()
                };
                assert!(rows(v) == rows(new));
                // Looking at single places gives up early on a slow machine.
                for v in [v, new] {
                    let all = 0..t.app.rope(v).len();
                    t.app.buffer_mut(v).scopes_in(all);
                }
                for _ in 0..20 {
                    let at = t.app.rope(v).floor_char(random(text.len()));
                    let scopes = |t: &mut Test, v| t.app.buffer_mut(v).scope_at(at);
                    assert_eq!(scopes(t, v), scopes(t, new));
                }
            };
            same(&mut t, &after);
            t.app.undo(v, false);
            same(&mut t, &text);
            t.app.undo(v, true);
            same(&mut t, &after);
        }
    }
}

/// A plugin with a lot to change can go from the end to the start, one part after
/// the other, and make it one step. Undoing that is like undoing a single change.
#[test]
fn glued_changes_are_like_one() {
    let mut t = Test::new("glued-changes");
    let text = "one two\nthree four\n".repeat(200);
    let changes: Vec<_> = (0..200)
        .map(|i| (i * 19 + 3..i * 19 + 4 + i % 7, ["", "\n\n", "é", "x\ny"][i % 4].as_bytes().to_vec()))
        .collect();
    // All at once, and in parts of several sizes.
    let mut results = vec![];
    for size in [200, 1, 7] {
        let v = t.open("", &text);
        let marks = |t: &Test, v: ViewId| t.app.view(v).regions["marks"].regions.clone();
        let regions = (0..text.len()).step_by(5).map(|i| Region::new(i, i + 3)).collect();
        t.app
            .view_mut(v)
            .regions
            .insert("marks".into(), remex_editor::view::RegionSet { regions, ..Default::default() });
        t.run("mark_undo_groups_for_gluing", "");
        for part in changes.rchunks(size) {
            t.app.step(v, "", &Value::Null, |app| !app.edit_all(v, part).is_empty());
        }
        t.run("glue_marked_undo_groups", "");
        let after = t.app.text(v);
        t.run("undo", "");
        assert_eq!(t.app.text(v), text);
        let undone = (marks(&t, v), t.app.view(v).row_count());
        t.run("redo", "");
        assert_eq!(t.app.text(v), after);
        assert_eq!(t.app.view(v).row_count(), after.lines().count() + 1);
        results.push((after, undone, marks(&t, v)));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
}

/// Plugins that follow changes get the place of each in several units, also if
/// many are in one line.
#[test]
fn places_of_changes() {
    let mut t = Test::new("change-places");
    t.app.plugins.wants_changes = true;
    let text = "é🐢ab\n\nżółw 𝒳𝒳 cd\n".repeat(30) + &"🐢é x".repeat(200);
    let v = t.open("", &text);
    let chars: Vec<usize> = text.char_indices().map(|c| c.0).collect();
    let changes: Vec<_> =
        chars.chunks(7).map(|c| (c[0]..*c.get(2).unwrap_or(&c[0]), "ü\n".as_bytes().to_vec())).collect();
    let mut got = vec![];
    t.app.step(v, "", &Value::Null, |app| {
        app.buffer_mut(v).take_changes();
        app.edit_all(v, &changes);
        got = app.buffer_mut(v).take_changes();
        true
    });
    let place = |at: usize| {
        let before = &text[..at];
        let line = before.rsplit('\n').next().unwrap();
        let numbers = [
            before.chars().count(),
            before.matches('\n').count(),
            line.chars().count(),
            line.encode_utf16().count(),
            line.len(),
        ];
        Value::Array(numbers.into_iter().map(Value::from).collect())
    };
    let expected: Vec<Value> = changes
        .iter()
        .rev()
        .map(|(r, new)| {
            let old = &text[r.clone()];
            let new = std::str::from_utf8(new).unwrap();
            let sizes = [Value::from(old.len()), Value::from(old.encode_utf16().count())];
            let [len8, len16] = sizes;
            vec![place(r.start), place(r.end), len8, len16, new.into()].into()
        })
        .collect();
    assert!(got.len() > 100);
    assert!(got == expected);
}

/// Rows are counted in a quicker way after changes than when a text is opened. Both
/// have to come to the same, also for giant lines and at the end of the text.
#[test]
fn rows_after_changes() {
    let mut t = Test::new("rows-after-changes");
    let mut seed = 11u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let giant = "é ".repeat(9000);
    for wrap in [false, true] {
        for _ in 0..60 {
            let mut piece = || match random(9) {
                0 => giant.clone(),
                1 => format!("{giant}\n"),
                2 => "\n".into(),
                3 => "short\n".repeat(random(900)),
                4 => "x".repeat(random(20_000)),
                _ => "a line that is long enough to wrap\n".repeat(random(4)),
            };
            let parts: Vec<String> = (0..8).map(|_| piece()).collect();
            let new: Vec<String> = (0..4).map(|_| piece()).collect();
            let v = t.open("", &parts.concat());
            t.app.view_mut(v).settings.set("word_wrap", Value::Bool(wrap));
            let rope = t.app.rope(v);
            t.app.view_mut(v).settings_changed(&rope);
            assert_eq!(t.app.view(v).wraps(), wrap);
            // Every second part is replaced.
            let (mut at, mut changes) = (0, vec![]);
            for (i, p) in parts.iter().enumerate() {
                if i % 2 == 0 {
                    changes.push((at..at + p.len(), new[i / 2].clone().into_bytes()));
                }
                at += p.len();
            }
            for step in ["change", "undo", "redo"] {
                if step == "change" {
                    t.app.edit(v, &changes);
                } else {
                    t.run(step, "");
                }
                let rope = t.app.rope(v);
                let quick = t.app.view(v).row_count();
                t.app.view_mut(v).relayout(&rope, None);
                assert_eq!(quick, t.app.view(v).row_count(), "{step}, wrap {wrap}");
            }
        }
    }
}
