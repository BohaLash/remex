//! Inserting snippets and moving through their fields.

use crate::app::App;
use crate::cmd_text::Changes;
use crate::motion as m;
use crate::region::Region;
use crate::snippet::{Expansion, SnippetFile, expand};
use crate::view::ViewId;
use remex_config::Value;
use std::collections::HashMap;
use std::ops::Range;

pub fn insert_snippet(app: &mut App, v: ViewId, args: &Value) {
    let content = match (args.str("contents"), args.str("name")) {
        (Some(c), _) => c.to_owned(),
        (None, Some(name)) => {
            let text = app.prefs.packages.read_text(name.strip_prefix("res://").unwrap_or(name));
            let Some(s) = text.and_then(|t| SnippetFile::parse(&t)) else {
                app.log(format!("snippet not found: {name}"));
                return;
            };
            s.content
        }
        _ => return,
    };
    let extra: HashMap<String, String> = (args.as_object().iter().flat_map(|m| m.iter()))
        .filter_map(|(k, v)| Some((k.to_owned(), v.to_text()?)))
        .collect();
    let ranges = app.view(v).selection.iter().map(Region::range).collect();
    insert(app, v, &content, ranges, &extra);
}

/// Variables a snippet can use at a position.
fn variables(
    app: &mut App,
    v: ViewId,
    r: &Range<usize>,
    extra: &HashMap<String, String>,
) -> HashMap<String, String> {
    let scopes = app.buffer_mut(v).scope_at(r.start);
    let mut vars = app.prefs.metadata.shell_vars(scopes);
    let b = app.buffer(v);
    let rope = &b.rope;
    let selection = rope.text(r.clone());
    let word = rope.text(m::word_at(rope, r.start, &app.view(v).options));
    let start = rope.line_start(r.start);
    let mut set = |k: &str, v: String| drop(vars.insert(k.to_owned(), v));
    for k in ["SELECTION", "TM_SELECTED_TEXT"] {
        set(k, selection.clone());
    }
    set("TM_CURRENT_LINE", rope.text(start..rope.line_end(r.start)));
    set("TM_CURRENT_WORD", word);
    set("TM_LINE_INDEX", rope.byte_to_line(r.start).to_string());
    set("TM_LINE_NUMBER", (rope.byte_to_line(r.start) + 1).to_string());
    set("TM_FILENAME", b.display_name());
    set("TM_FILEPATH", b.file.as_ref().map_or(String::new(), |f| f.display().to_string()));
    set("TM_FULLNAME", std::env::var("USER").unwrap_or_default());
    set("TM_TAB_SIZE", app.view(v).options.tab_size.to_string());
    set("TM_SOFT_TABS", if app.view(v).options.spaces { "YES" } else { "NO" }.into());
    for (k, x) in extra {
        set(k, x.clone());
    }
    vars
}

pub fn insert(
    app: &mut App,
    v: ViewId,
    content: &str,
    ranges: Vec<Range<usize>>,
    extra: &HashMap<String, String>,
) {
    let o = app.view(v).options.clone();
    let rope = app.rope(v);
    let mut changes: Changes = Vec::new();
    let mut expansions: Vec<Expansion> = Vec::new();
    for r in ranges {
        let vars = variables(app, v, &r, extra);
        let start = rope.line_start(r.start);
        let indent = rope.text(start..m::first_non_blank(&rope, start).min(r.start));
        let tab = if o.spaces { " ".repeat(o.tab_size) } else { "\t".into() };
        let e = expand(content, &indent, &tab, &|k| vars.get(k).cloned());
        changes.push((r, e.text.clone().into_bytes()));
        expansions.push(e);
    }
    let batch = app.edit(v, &changes);
    if batch.is_empty() {
        return;
    }
    // Fields with the same number are visited together at all cursors.
    let stops = expansions.iter().map(|e| e.fields.len()).max().unwrap_or(0);
    let mut fields = vec![Vec::new(); stops];
    for (e, done) in expansions.iter().zip(&batch.edits) {
        for (i, ranges) in e.fields.iter().enumerate() {
            fields[i]
                .extend(ranges.iter().map(|r| Region::new(done.new_start + r.start, done.new_start + r.end)));
        }
    }
    let view = app.view_mut(v);
    let first = fields.first().cloned().unwrap_or_default();
    // A snippet with a single place to be needs no fields.
    if fields.len() > 1 {
        view.fields = fields;
        view.field = 0;
    }
    if !first.is_empty() {
        app.select(v, first);
    }
}

pub fn go_field(app: &mut App, v: ViewId, by: isize) {
    let view = app.view_mut(v);
    let Some(next) = view.field.checked_add_signed(by).filter(|n| *n < view.fields.len()) else { return };
    view.field = next;
    let regions = view.fields[next].clone();
    if next + 1 == view.fields.len() {
        view.fields.clear();
        view.field = 0;
    }
    if !regions.is_empty() {
        app.select(v, regions);
    }
}
