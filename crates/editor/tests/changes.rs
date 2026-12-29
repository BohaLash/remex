//! Many changes at once, which take a shorter way than single ones.

mod common;

use common::Test;
use remex_config::Value;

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
