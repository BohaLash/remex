//! Bookmarks and the mark.

use crate::app::App;
use crate::region::Region;
use crate::view::{RegionSet, ViewId, region_flags};
use remex_config::Value;

fn key(args: &Value) -> String {
    args.str("name").unwrap_or("bookmarks").to_owned()
}

fn set(app: &mut App, v: ViewId, key: String, regions: Vec<Region>) {
    let icon = if key == "bookmarks" { "bookmark" } else { "dot" };
    let set = RegionSet {
        regions,
        scope: "bookmarks".into(),
        icon: icon.into(),
        flags: region_flags::HIDDEN | region_flags::PERSISTENT,
        annotations: vec![],
    };
    app.view_mut(v).regions.insert(key, set);
}

pub fn toggle(app: &mut App, v: ViewId, args: &Value) {
    let key = key(args);
    let mut marks = app.view(v).regions.get(&key).map_or(vec![], |s| s.regions.clone());
    let rope = app.rope(v);
    for r in app.view(v).selection.iter() {
        let line = rope.line_start(r.b)..=rope.line_end(r.b);
        let before = marks.len();
        marks.retain(|m| !line.contains(&m.b));
        if marks.len() == before {
            marks.push(*r);
        }
    }
    marks.sort_by_key(Region::begin);
    set(app, v, key, marks);
}

pub fn go(app: &mut App, v: ViewId, args: &Value, forward: bool) {
    let Some(marks) = app.view(v).regions.get(&key(args)).map(|s| s.regions.clone()) else { return };
    let at = app.view(v).selection.first().b;
    let next = if forward {
        marks.iter().find(|m| m.b > at).or(marks.first())
    } else {
        marks.iter().rev().find(|m| m.b < at).or(marks.last())
    };
    if let Some(next) = next.copied() {
        app.add_jump(v);
        app.select(v, vec![next]);
    }
}

pub fn clear(app: &mut App, v: ViewId, args: &Value) {
    app.view_mut(v).regions.remove(&key(args));
}

pub fn select_all(app: &mut App, v: ViewId, args: &Value) {
    if let Some(marks) =
        app.view(v).regions.get(&key(args)).map(|s| s.regions.clone()).filter(|m| !m.is_empty())
    {
        app.select(v, marks);
    }
}

pub fn set_mark(app: &mut App, v: ViewId) {
    let regions = app.view(v).selection.iter().map(|r| Region::caret(r.b)).collect();
    set(app, v, "mark".into(), regions);
}

pub fn with_mark(app: &mut App, v: ViewId, action: &str) {
    let Some(marks) = app.view(v).regions.get("mark").map(|s| s.regions.clone()) else { return };
    let s = app.view(v).selection.clone();
    let regions = s.iter().zip(marks.iter().chain(std::iter::repeat(&marks[0])));
    match action {
        "swap" => {
            let now = s.iter().map(|r| Region::caret(r.b)).collect();
            app.select(v, marks);
            set(app, v, "mark".into(), now);
        }
        action => {
            let regions = regions.map(|(r, m)| Region::new(m.b, r.b)).collect();
            app.select(v, regions);
            if action == "delete" {
                let text = crate::cmd_text::selected_text(app, v, "\n");
                app.histories.entry("kill_ring".into()).or_default().push(text);
                crate::cmd_text::replace_selection(app, v, |_, _| vec![]);
            }
        }
    }
}
