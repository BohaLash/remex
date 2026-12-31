//! Commands that act on the text and the selection of one view.

use crate::WindowId;
use crate::app::App;
use crate::motion as m;
use crate::region::{Region, Selection};
use crate::view::{Options, ViewId};
use remex_config::{Map, Value};
use remex_text::Rope;
use std::ops::Range;

pub type Changes = Vec<(Range<usize>, Vec<u8>)>;

pub fn run(app: &mut App, v: ViewId, name: &str, args: &Value) -> bool {
    let flag = |k: &str, default: bool| args.bool(k).unwrap_or(default);
    match name {
        "insert" => insert(app, v, args.str("characters").unwrap_or("")),
        "append" => append(app, v, args),
        "insert_snippet" => crate::cmd_snippet::insert_snippet(app, v, args),
        "next_field" => crate::cmd_snippet::go_field(app, v, 1),
        "prev_field" => crate::cmd_snippet::go_field(app, v, -1),
        "clear_fields" => app.view_mut(v).fields.clear(),
        "left_delete" => delete(app, v, delete_left),
        "right_delete" => delete(app, v, |rope, at, _| at..m::next_cluster(rope, at)),
        "delete_word" => {
            let (forward, sub) = (flag("forward", true), flag("sub_words", false));
            delete(app, v, |rope, at, o| m::deleted_word(rope, at, forward, sub, o));
        }
        "move" => move_by(app, v, args),
        "move_to" => move_to(app, v, args),
        "scroll_lines" => {
            let h = f64::from(app.view(v).line_height());
            app.view_mut(v).scroll_by(0.0, -args.get("amount").and_then(Value::as_f64).unwrap_or(1.0) * h);
        }
        "show_at_center" => {
            let (view, b) = app.both(v);
            view.show(&b.rope, view.selection.first().b, true);
        }
        "select_all" => {
            let (view, b) = app.both(v);
            let end = view.skip_hidden(&b.rope, b.rope.len(), false);
            app.select(v, vec![Region::new(0, end)]);
        }
        "single_selection" => {
            let first = app.view(v).selection.first();
            app.select(v, vec![first]);
        }
        "invert_selection" => invert_selection(app, v),
        "split_selection_into_lines" => split_into_lines(app, v),
        "select_lines" => select_lines(app, v, flag("forward", true)),
        "expand_selection" => crate::cmd_select::expand(app, v, args.str("to").unwrap_or("smart")),
        "expand_selection_to_paragraph" => crate::cmd_select::to_paragraph(app, v),
        "undo" => drop(app.undo(v, false)),
        "redo" => drop(app.undo(v, true)),
        "redo_or_repeat" => {
            if app.buffer(v).can_redo() {
                app.undo(v, true);
            } else if let Some(step) = app.buffer(v).last_command().cloned() {
                run(app, v, &step.command, &step.args);
            }
        }
        "mark_undo_groups_for_gluing" => app.buffer_mut(v).mark_for_glue(false),
        "maybe_mark_undo_groups_for_gluing" => app.buffer_mut(v).mark_for_glue(true),
        "unmark_undo_groups_for_gluing" => app.buffer_mut(v).unmark_for_glue(),
        "glue_marked_undo_groups" => app.buffer_mut(v).glue(),
        // Several commands as one step.
        "sequence" => {
            for c in args.get("commands").map_or(&[][..], Value::items) {
                if let Some(name) = c.items().first().and_then(Value::as_str) {
                    let args = c.items().get(1).unwrap_or(&Value::Null);
                    let _ = run(app, v, name, args) || app.plugins_run_text(v, name, args);
                }
            }
        }
        "soft_undo" | "soft_redo" => {
            app.soft_undo(v, name == "soft_redo");
        }
        "cut" | "copy" => copy(app, v, name == "cut"),
        "paste" => {
            if let Some(text) = app.platform.clipboard() {
                paste(app, v, &text, false);
            }
        }
        "paste_and_indent" => {
            if let Some(text) = app.platform.clipboard() {
                paste(app, v, &text, true);
            }
        }
        "paste_selection_clipboard" => {
            if let Some(text) = app.platform.selected_elsewhere() {
                paste(app, v, &text, false);
            }
        }
        "paste_text" => paste(app, v, args.str("text").unwrap_or(""), false),
        "indent" | "unindent" => crate::cmd_lines::shift(app, v, name == "indent"),
        "reindent" => crate::indent::reindent(app, v, flag("force_indent", true), flag("single_line", true)),
        "toggle_comment" => crate::cmd_lines::toggle_comment(app, v, flag("block", false)),
        "join_lines" => crate::cmd_lines::join(app, v),
        "duplicate_line" => crate::cmd_lines::duplicate(app, v),
        "swap_line_up" => crate::cmd_lines::swap(app, v, true),
        "swap_line_down" => crate::cmd_lines::swap(app, v, false),
        "sort_lines" => crate::cmd_lines::sort(
            app,
            v,
            flag("case_sensitive", false),
            flag("reverse", false),
            flag("remove_duplicates", false),
        ),
        "permute_lines" => crate::cmd_lines::permute(app, v, args.str("operation").unwrap_or("reverse")),
        "sort_selection" => {
            let case = flag("case_sensitive", false);
            crate::cmd_lines::permute_selection(app, v, |t| {
                t.sort_by_cached_key(|s| if case { s.clone() } else { s.to_lowercase() });
            });
        }
        "permute_selection" => {
            let op = args.str("operation").unwrap_or("reverse").to_owned();
            crate::cmd_lines::permute_selection(app, v, |t| crate::cmd_lines::permute_list(t, &op));
        }
        "wrap_lines" => crate::cmd_lines::wrap(app, v, args.get("width").and_then(Value::as_i64)),
        "expand_tabs" | "unexpand_tabs" => {
            crate::cmd_lines::convert_tabs(app, v, name == "expand_tabs", flag("set_translate_tabs", false))
        }
        "trim_trailing_white_space" => crate::cmd_lines::trim(app, v),
        "add_final_newline" => {
            let len = app.buffer(v).rope.len();
            let s = app.view(v).selection.clone();
            app.edit(v, &[(len..len, b"\n".to_vec())]);
            app.set_selection(v, s);
        }
        "transpose" => transpose(app, v),
        "upper_case" => change_words(app, v, |s| s.to_uppercase()),
        "lower_case" => change_words(app, v, |s| s.to_lowercase()),
        "title_case" => change_words(app, v, title_case),
        "swap_case" => change_words(app, v, swap_case),
        "rot13" => change_words(app, v, |s| s.chars().map(rot13).collect()),
        "encode_html_entities" => change_words(app, v, encode_entities),
        "convert_ident_case" => {
            let kind = args.str("case").unwrap_or("snake").to_owned();
            change_words(app, v, |s| convert_ident(s, &kind));
        }
        "fold" => crate::cmd_fold::fold(app, v),
        "unfold" => crate::cmd_fold::unfold(app, v),
        "fold_all" => crate::cmd_fold::by_level(app, v, 1),
        "unfold_all" => crate::cmd_fold::unfold_all(app, v),
        "fold_by_level" => {
            crate::cmd_fold::by_level(app, v, args.get("level").and_then(Value::as_i64).unwrap_or(1) as usize)
        }
        "fold_tag_attributes" => crate::cmd_fold::tag_attributes(app, v),
        "fold_at" => {
            let at = args.get("at").and_then(Value::as_i64).unwrap_or(0) as usize;
            crate::cmd_fold::toggle_at(app, v, at);
        }
        "close_tag" => crate::cmd_select::close_tag(app, v, flag("insert_slash", false)),
        "auto_indent_tag" => {
            let mut m = Map::new();
            m.insert("contents", "\n\t$0\n");
            crate::cmd_snippet::insert_snippet(app, v, &Value::Object(m));
        }
        "wrap_block" => {
            let (begin, end) = (args.str("begin").unwrap_or("{"), args.str("end").unwrap_or("}"));
            crate::cmd_lines::wrap_block(app, v, begin, end);
        }
        "goto_line" => {
            let line = args.get("line").and_then(|l| l.to_text()?.parse().ok());
            app.add_jump(v);
            app.go_to(v, line.unwrap_or(1), 1);
        }
        // For pages that plugins make out of HTML.
        "remex_set_text" => app.set_text(v, args.str("text").unwrap_or("")),
        "add_jump_record" => app.add_jump(v),
        "toggle_bookmark" => crate::cmd_marks::toggle(app, v, args),
        "next_bookmark" => crate::cmd_marks::go(app, v, args, true),
        "prev_bookmark" => crate::cmd_marks::go(app, v, args, false),
        "clear_bookmarks" => crate::cmd_marks::clear(app, v, args),
        "select_all_bookmarks" => crate::cmd_marks::select_all(app, v, args),
        "set_mark" => crate::cmd_marks::set_mark(app, v),
        "select_to_mark" => crate::cmd_marks::with_mark(app, v, "select"),
        "delete_to_mark" => crate::cmd_marks::with_mark(app, v, "delete"),
        "swap_with_mark" => crate::cmd_marks::with_mark(app, v, "swap"),
        "yank" => {
            if let Some(text) = app.histories.get("kill_ring").and_then(|k| k.last()).cloned() {
                paste(app, v, &text, false);
            }
        }
        "add_to_kill_ring" => {
            let text = selected_text(app, v, "\n");
            app.histories.entry("kill_ring".into()).or_default().push(text);
        }
        "next_modification" => crate::cmd_diff::go(app, v, true),
        "prev_modification" => crate::cmd_diff::go(app, v, false),
        "next_misspelling" => crate::spell::go(app, v, true),
        "prev_misspelling" => crate::spell::go(app, v, false),
        "correct_word" => crate::spell::correct(app, v, args.str("word").unwrap_or("")),
        "add_word" => crate::spell::learn(app, v, args, "added_words"),
        "ignore_word" => crate::spell::learn(app, v, args, "ignored_words"),
        "toggle_inline_diff" => crate::cmd_diff::toggle(app, v, args),
        "revert_hunk" | "revert_modification" => crate::cmd_diff::revert(app, v),
        "drag_select" => app.drag_select = Some((v, args.clone())),
        "toggle_overwrite" => app.view_mut(v).overwrite ^= true,
        "set_setting" => {
            let Some(key) = args.str("setting").map(str::to_owned) else { return true };
            app.view_mut(v).settings.set(&key, args.get("value").cloned().unwrap_or_default());
            app.view_setting_changed(v, &key);
        }
        "toggle_setting" => {
            let Some(key) = args.str("setting").map(str::to_owned) else { return true };
            let on = app.view(v).settings.get(&key).is_some_and(|x| x.truthy() && x.as_str() != Some("auto"));
            app.view_mut(v).settings.set(&key, Value::Bool(!on));
            app.view_setting_changed(v, &key);
        }
        "set_file_type" => {
            if let Some(s) = args.str("syntax") {
                app.set_syntax(v, s);
            }
        }
        "set_line_ending" => {
            if let Some(e) = args.str("type").and_then(remex_text::LineEnding::from_name) {
                let b = app.buffer_mut(v);
                if b.line_ending != e && b.huge.is_none() {
                    b.line_ending = e;
                    b.mark_unsaved();
                }
            }
        }
        "set_encoding" => {
            if let Some(e) = args.str("encoding").and_then(remex_text::Encoding::from_name) {
                let b = app.buffer_mut(v);
                if b.encoding != e && b.huge.is_none() {
                    b.encoding = e;
                    b.mark_unsaved();
                }
            }
        }
        "detect_indentation" => app.detect_indentation(v, true),
        "auto_complete" => crate::complete::command(app, v, args),
        "hide_auto_complete" => app.completions.hide(),
        "insert_best_completion" => crate::complete::insert_best(app, v, args),
        "replace_completion_with_auto_complete" => {
            if app.buffer(v).last_command().is_some_and(|s| s.command == "insert_best_completion") {
                app.undo(v, false);
            }
            crate::complete::command(app, v, &Value::Null);
        }
        "commit_completion" => crate::complete::commit(app, v),
        "expand_snippet" => crate::complete::expand_snippet(app, v),
        "run_macro_file" => {
            let Some(file) = args.str("file") else { return true };
            let path = file.strip_prefix("res://").unwrap_or(file);
            let Some(steps) = app.prefs.packages.read_json(path) else {
                app.log(format!("macro not found: {path}"));
                return true;
            };
            for s in steps.items() {
                if let Some(c) = s.str("command") {
                    app.run_text(v, c, s.get("args").unwrap_or(&Value::Null));
                }
            }
        }
        "run_macro" => {
            for (command, args) in app.macros.steps.clone() {
                app.run(&command, &args);
            }
        }
        _ => return crate::cmd_find::run_text(app, v, name, args),
    }
    // Commands leave the last cursor in view unless they are about scrolling.
    if !matches!(
        name,
        "scroll_lines"
            | "show_at_center"
            | "select_all"
            | "set_setting"
            | "toggle_setting"
            | "fold"
            | "unfold"
            | "unfold_all"
            | "fold_all"
            | "drag_select"
            | "invert_selection"
            | "mark_undo_groups_for_gluing"
            | "maybe_mark_undo_groups_for_gluing"
            | "unmark_undo_groups_for_gluing"
            | "glue_marked_undo_groups"
            | "fold_by_level"
            | "fold_at"
            | "fold_tag_attributes"
            | "auto_complete"
            | "hide_auto_complete"
            | "copy"
            | "add_final_newline"
            | "trim_trailing_white_space"
            | "detect_indentation"
            | "set_encoding"
            | "set_line_ending"
            | "set_file_type"
            | "append"
            | "split_selection_into_lines"
            | "single_selection"
    ) && app.views.contains_key(&v)
    {
        app.show_selection(v);
    }
    true
}

/// Selects what is not selected. Carets divide it.
fn invert_selection(app: &mut App, v: ViewId) {
    let mut from = 0;
    let mut rest = Vec::new();
    for r in app.view(v).selection.iter() {
        rest.push(Region::new(from, r.begin()));
        from = r.end();
    }
    rest.push(Region::new(from, app.buffer(v).rope.len()));
    rest.retain(|r| !r.is_empty());
    if rest.is_empty() {
        rest.push(Region::caret(0));
    }
    app.select(v, rest);
}

/// Replaces every selected region and leaves a caret behind each.
pub fn replace_selection(app: &mut App, v: ViewId, mut text: impl FnMut(usize, &Region) -> Vec<u8>) {
    let changes: Changes =
        app.view(v).selection.iter().enumerate().map(|(i, r)| (r.range(), text(i, r))).collect();
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        app.select(v, batch.edits.iter().map(|e| Region::caret(e.new_end)).collect());
    }
}

/// More lines than these are inserted as they are.
const MOST_LINES: usize = 5000;

fn insert(app: &mut App, v: ViewId, text: &str) {
    if text == "\n" {
        return crate::indent::new_line(app, v);
    }
    // Each line gets its indentation, as if it was typed.
    if text.contains('\n')
        && app.view(v).settings.bool("auto_indent", true)
        && text.bytes().filter(|b| *b == b'\n').count() < MOST_LINES
    {
        crate::indent::insert_lines(app, v, text);
        return;
    }
    let view = app.view(v);
    let o = view.options.clone();
    let overwrite = view.overwrite;
    if text.contains('\t') && o.spaces {
        // Tabs go to the next stop.
        let rope = app.rope(v);
        let size = o.tab_size.max(1);
        return replace_selection(app, v, |_, r| {
            crate::api::expand_tabs(&rope, r.begin(), text, size).into_bytes()
        });
    }
    if overwrite {
        let rope = app.rope(v);
        let s = app.view(v).selection.map(|r| match rope.char_at(r.b) {
            Some(c) if r.is_empty() && c != '\n' => Region::new(r.a, rope.next_char(r.b)),
            _ => *r,
        });
        app.set_selection(v, s);
    }
    replace_selection(app, v, |_, _| text.as_bytes().to_vec());
    crate::indent::after_insert(app, v, text);
}

/// Adds text at the end. A caret there goes along, if there was any text.
fn append(app: &mut App, v: ViewId, args: &Value) {
    let force = args.bool("force").unwrap_or(false);
    if app.buffer(v).read_only && !force {
        return;
    }
    let view = app.view(v);
    let follows = args.bool("scroll_to_end").unwrap_or(false) && view.scroll.1 >= view.end_scroll();
    let rope = app.rope(v);
    let len = rope.len();
    let selection = view.selection.clone();
    let text = crate::api::without_tabs(app, v, &rope, len, args.str("characters").unwrap_or(""));
    let b = app.buffer_mut(v);
    let read_only = std::mem::take(&mut b.read_only);
    let batch = app.edit(v, &[(len..len, text.into_bytes())]);
    app.buffer_mut(v).read_only = read_only;
    let end = app.buffer(v).rope.len();
    if !batch.is_empty() {
        let to = |at: usize| if at == len && len > 0 { end } else { at };
        app.set_selection(v, selection.map(|r| Region { a: to(r.a), b: to(r.b), ..*r }));
    }
    if follows {
        let (view, b) = app.both(v);
        let x = view.scroll.0;
        view.show(&b.rope, end, false);
        view.scroll.0 = x;
    }
}

fn delete_left(rope: &Rope, at: usize, o: &Options) -> Range<usize> {
    let start = rope.line_start(at);
    if o.spaces && at > start && rope.byte_at(at - 1) == Some(b' ') {
        // Within the indentation a whole step is removed.
        let before = rope.bytes(start..at);
        if before.iter().all(|b| *b == b' ') {
            let n = before.len() % o.tab_size;
            return at - if n == 0 { o.tab_size.min(before.len()) } else { n }..at;
        }
    }
    m::prev_cluster(rope, at)..at
}

fn delete(app: &mut App, v: ViewId, reach: impl Fn(&Rope, usize, &Options) -> Range<usize>) {
    let rope = app.rope(v);
    let view = app.view(v);
    let o = &view.options;
    let any_text = view.selection.has_text();
    let mut changes: Changes = Vec::new();
    for r in view.selection.iter() {
        let range = if any_text { r.range() } else { reach(&rope, r.b, o) };
        match changes.last_mut() {
            Some(last) if range.start <= last.0.end => last.0.end = last.0.end.max(range.end),
            _ => changes.push((range, vec![])),
        }
    }
    changes.retain(|c| !c.0.is_empty());
    if changes.is_empty() {
        return;
    }
    app.edit(v, &changes);
}

/// Moves all cursors with `f`, keeping the anchor when extending.
fn each_cursor(app: &mut App, v: ViewId, extend: bool, f: impl Fn(&Region) -> Region) {
    let (view, b) = app.both(v);
    let s = view.selection.map(|r| {
        let to = f(r);
        let to = Region { b: view.skip_hidden(&b.rope, to.b, to.b > r.b), ..to };
        Region { a: if extend { r.a } else { to.b }, ..to }
    });
    app.set_selection(v, s);
}

fn move_by(app: &mut App, v: ViewId, args: &Value) {
    let forward = args.bool("forward").unwrap_or(true);
    let extend = args.bool("extend").unwrap_or(false);
    let by = args.str("by").unwrap_or("characters");
    let count = args.get("amount").and_then(Value::as_i64).unwrap_or(1).max(1);
    let rope = app.rope(v);
    let o = app.view(v).options.clone();
    match by {
        "characters" => each_cursor(app, v, extend, |r| {
            // Without shift a selection collapses to its edge first.
            if !extend && !r.is_empty() {
                return Region::caret(if forward { r.end() } else { r.begin() });
            }
            let step = if forward { m::next_cluster } else { m::prev_cluster };
            Region::caret((0..count).fold(r.b, |at, _| step(&rope, at)))
        }),
        "words" | "word_ends" | "subwords" | "subword_ends" => {
            let step =
                |at, _| m::find_class(&rope, at, forward, m::stops(by), &o.separators, &o.sub_separators);
            each_cursor(app, v, extend, |r| Region::caret((0..count).fold(r.b, step)));
        }
        "stops" => {
            use m::class::*;
            let flags = [
                ("word_begin", WORD_START),
                ("word_end", WORD_END),
                ("punct_begin", PUNCTUATION_START),
                ("punct_end", PUNCTUATION_END),
                ("sub_word_begin", SUB_WORD_START),
                ("sub_word_end", SUB_WORD_END),
                ("line_begin", LINE_START),
                ("line_end", LINE_END),
                ("empty_line", EMPTY_LINE),
            ];
            let on = flags.iter().filter(|f| args.bool(f.0) == Some(true));
            let classes = on.fold(0, |all, f| all | f.1);
            let separators = args.str("separators").unwrap_or(&o.separators);
            each_cursor(app, v, extend, |r| {
                Region::caret(m::find_class(&rope, r.b, forward, classes, separators, &o.sub_separators))
            });
        }
        "lines" | "pages" => {
            let view = app.view(v);
            let page = ((view.size.1 / view.line_height()) as i64 - 2).max(1);
            let rows = if by == "pages" { page * count } else { count };
            vertical(app, v, if forward { rows } else { -rows }, extend);
            if by == "pages" {
                let view = app.view_mut(v);
                let dy = rows as f64 * f64::from(view.line_height());
                view.scroll.1 += if forward { dy } else { -dy };
                view.clamp_scroll();
            }
        }
        _ => {}
    }
}

/// Moves by rows of the display, aiming for the original column.
fn vertical(app: &mut App, v: ViewId, rows: i64, extend: bool) {
    let rope = app.rope(v);
    let view = app.view(v);
    let last = view.row_count() as i64 - 1;
    let s = view.selection.map(|r| {
        let from = if extend || r.is_empty() {
            r.b
        } else if rows > 0 {
            r.end()
        } else {
            r.begin()
        };
        let (row, x) = view.locate(&rope, from);
        let x = r.x.unwrap_or(x);
        let to = row as i64 + rows;
        let at = if to < 0 {
            0
        } else if to > last {
            rope.len()
        } else {
            view.hit_row(&rope, to as usize, x, false)
        };
        let at = view.skip_hidden(&rope, at, rows < 0);
        Region { a: if extend { r.a } else { at }, b: at, x: Some(x) }
    });
    app.set_selection(v, s);
}

fn move_to(app: &mut App, v: ViewId, args: &Value) {
    let extend = args.bool("extend").unwrap_or(false);
    let rope = app.rope(v);
    match args.str("to").unwrap_or("") {
        "bof" => each_cursor(app, v, extend, |_| Region::caret(0)),
        "eof" => each_cursor(app, v, extend, |_| Region::caret(rope.len())),
        to @ ("bol" | "eol") => {
            let view = app.view(v);
            let ends: Vec<Region> = view
                .selection
                .iter()
                .map(|r| {
                    let (row, x) = view.locate(&rope, r.b);
                    let edge = view.hit_row(&rope, row, if to == "bol" { 0.0 } else { f32::MAX }, false);
                    if to == "eol" {
                        return Region { x: None, ..Region::caret(edge) };
                    }
                    // Toggles between the first character and the edge.
                    let first = m::first_non_blank(&rope, rope.line_start(r.b));
                    let (first_row, first_x) = view.locate(&rope, first);
                    Region::caret(if first_row == row && (x > first_x || x == 0.0) && r.b != first {
                        first
                    } else {
                        edge
                    })
                })
                .collect();
            let regions = view.selection.iter().zip(ends);
            let s = regions.map(|(r, to)| Region { a: if extend { r.a } else { to.b }, ..to }).collect();
            app.select(v, s);
        }
        "hardbol" => each_cursor(app, v, extend, |r| Region::caret(rope.line_start(r.b))),
        "hardeol" => each_cursor(app, v, extend, |r| Region::caret(rope.line_end(r.b))),
        "brackets" => crate::cmd_select::to_bracket(app, v, extend),
        _ => {}
    }
}

/// Splits selections at the ends of lines, or if there are none into words.
fn split_into_lines(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    let mut out = Vec::new();
    if s.iter().any(|r| rope.line_end(r.begin()) < r.end()) {
        let view = app.view(v);
        for r in s.iter().flat_map(|r| view.shown_parts(r.range())).map(|r| Region::new(r.start, r.end)) {
            let mut at = r.begin();
            while rope.line_end(at) < r.end() {
                out.push(Region::new(at, rope.line_end(at)));
                at = rope.line_end(at) + 1;
            }
            if at < r.end() || r.is_empty() {
                out.push(Region::new(at, r.end()));
            }
        }
    } else {
        let o = app.view(v).options.clone();
        for r in s.iter() {
            let mut at = r.begin();
            while at <= r.end() {
                let w = m::word_at(&rope, at, &o);
                let is_word = rope.char_at(w.start).is_some_and(|c| m::is_word_char(c, &o));
                if is_word && !w.is_empty() && !(w.start < r.begin() && r.end() < w.end) {
                    out.push(Region::new(w.start.max(r.begin()), w.end.min(r.end())));
                }
                at = if is_word { w.end.max(at) + 1 } else { m::next_cluster(&rope, at).max(at + 1) };
            }
        }
        if out.is_empty() {
            out.push(s.first());
        }
    }
    app.select(v, out);
}

/// Adds a caret above or below every cursor.
fn select_lines(app: &mut App, v: ViewId, forward: bool) {
    let rope = app.rope(v);
    let view = app.view(v);
    let mut out = view.selection.to_vec();
    for r in view.selection.iter() {
        let (row, x) = view.locate(&rope, r.b);
        let x = r.x.unwrap_or(x);
        let to = if forward { row + 1 } else { row.wrapping_sub(1) };
        if to < view.row_count() {
            out.push(Region { x: Some(x), ..Region::caret(view.hit_row(&rope, to, x, false)) });
        }
    }
    app.select(v, out);
    let s = &app.view(v).selection;
    let at = if forward { s.last() } else { s.first() }.b;
    let (view, b) = app.both(v);
    view.show(&b.rope, at, false);
}

pub fn selected_text(app: &App, v: ViewId, separator: &str) -> String {
    let (rope, view) = (&app.buffer(v).rope, app.view(v));
    let text = |r: &Region| view.shown_parts(r.range()).into_iter().map(|p| rope.text(p)).collect::<String>();
    view.selection.iter().filter(|r| !r.is_empty()).map(text).collect::<Vec<_>>().join(separator)
}

/// More than this is not given to other applications.
const MAX_SHARED: usize = 16 << 20;

impl App {
    /// Is there selected text that other applications may get?
    pub fn can_share_selection(&self, window: WindowId) -> bool {
        let Some(v) = self.window(window).and_then(|w| w.focused_view()) else { return false };
        let selection = &self.view(v).selection;
        selection.has_text() && selection.iter().map(|r| r.range().len()).sum::<usize>() <= MAX_SHARED
    }

    /// The selected text for other applications, one selection in a line.
    pub fn shared_selection(&self, window: WindowId) -> Option<String> {
        let v = self.window(window)?.focused_view()?;
        self.can_share_selection(window).then(|| selected_text(self, v, "\n"))
    }

    /// May other applications replace the selected text?
    pub fn can_replace_selection(&self, window: WindowId) -> bool {
        let v = self.window(window).and_then(|w| w.focused_view());
        v.is_some_and(|v| !self.buffer(v).read_only)
    }
}

fn copy(app: &mut App, v: ViewId, cut: bool) {
    let rope = app.rope(v);
    let view = app.view(v);
    let whole = !view.selection.has_text();
    if whole && !view.settings.bool("copy_with_empty_selection", true) {
        return;
    }
    let text = if whole {
        // Without a selection the lines of the cursors are copied.
        let mut lines: Vec<Range<usize>> = view
            .selection
            .iter()
            .map(|r| rope.line_start(r.b)..(rope.line_end(r.b) + 1).min(rope.len()))
            .collect();
        lines.dedup();
        if cut {
            let changes: Changes = lines.iter().map(|r| (r.clone(), vec![])).collect();
            app.edit(v, &changes);
        }
        let text: String = lines.into_iter().map(|r| rope.text(r)).collect();
        if text.ends_with('\n') { text } else { text + "\n" }
    } else {
        let text = selected_text(app, v, "\n");
        if cut {
            replace_selection(app, v, |_, _| vec![]);
        }
        text
    };
    app.platform.set_clipboard(&text);
    app.line_clipboard = whole.then(|| text.clone());
    app.clipboard_history.retain(|t| *t != text);
    app.clipboard_history.insert(0, text);
    app.clipboard_history.truncate(15);
}

pub fn paste(app: &mut App, v: ViewId, text: &str, indent: bool) {
    let text =
        if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_owned() };
    // Inputs hold a single line.
    let text = if app.view(v).is_widget() && !app.view(v).settings.bool("multi_line", false) {
        text.trim_end_matches('\n').to_owned()
    } else {
        text
    };
    let s = app.view(v).selection.clone();
    let rope = app.rope(v);
    if app.line_clipboard.as_deref() == Some(&text) && !s.has_text() && !indent {
        // Whole lines go above the line of the cursor.
        let mut starts: Vec<usize> = s.iter().map(|r| rope.line_start(r.b)).collect();
        starts.dedup();
        let changes: Changes = starts.into_iter().map(|at| (at..at, text.as_bytes().to_vec())).collect();
        app.edit(v, &changes);
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let spread =
        s.len() > 1 && (lines.len() == s.len() || (lines.len() == s.len() + 1 && text.ends_with('\n')));
    let o = app.view(v).options.clone();
    replace_selection(app, v, |i, r| {
        if spread {
            return lines[i].as_bytes().to_vec();
        }
        if indent {
            let start = rope.line_start(r.begin());
            let columns = m::indent_columns(&rope.text(start..r.begin()), o.tab_size);
            return reindent_block(&text, columns, &o).into_bytes();
        }
        text.as_bytes().to_vec()
    });
}

/// Moves a block so that its least indented line gets `columns`.
fn reindent_block(text: &str, columns: usize, o: &Options) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let filled = lines.iter().filter(|l| !l.trim().is_empty());
    let least = filled.map(|l| m::indent_columns(l, o.tab_size)).min().unwrap_or(0);
    let mut out = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        let body = l.trim_start_matches([' ', '\t']);
        if body.is_empty() {
            out.push(String::new());
            continue;
        }
        let own = m::indent_columns(l, o.tab_size) - least;
        out.push(m::indent_text(own + if i == 0 { 0 } else { columns }, o) + body);
    }
    out.join("\n")
}

fn transpose(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let s = app.view(v).selection.clone();
    if s.len() > 1 && s.iter().all(|r| !r.is_empty()) {
        // Rotates the selected texts.
        let texts: Vec<Vec<u8>> = s.iter().map(|r| rope.bytes(r.range())).collect();
        let n = texts.len();
        let changes: Changes =
            s.iter().enumerate().map(|(i, r)| (r.range(), texts[(i + n - 1) % n].clone())).collect();
        let batch = app.edit(v, &changes);
        app.select(v, batch.edits.iter().map(|e| Region::new(e.new_start, e.new_end)).collect());
        return;
    }
    let mut changes: Changes = Vec::new();
    for r in s.iter().filter(|r| r.is_empty()) {
        let mid = r.b;
        let (a, b) = (m::prev_cluster(&rope, mid), m::next_cluster(&rope, mid));
        if a < mid && mid < b && changes.last().is_none_or(|c| c.0.end <= a) {
            changes.push((a..b, [rope.bytes(mid..b), rope.bytes(a..mid)].concat()));
        }
    }
    let batch = app.edit(v, &changes);
    if !batch.is_empty() {
        app.select(v, batch.edits.iter().map(|e| Region::caret(e.new_end)).collect());
    } else if s.len() == 1 && s.first() == Region::caret(0) {
        app.select(v, vec![Region::caret(m::next_cluster(&rope, 0))]);
    }
}

/// Changes selected text, or the words at the cursors.
fn change_words(app: &mut App, v: ViewId, f: impl Fn(&str) -> String) {
    let rope = app.rope(v);
    let view = app.view(v);
    let before = view.selection.clone();
    let mut changes: Changes = Vec::new();
    for r in before.iter() {
        let range = if r.is_empty() { m::word_at(&rope, r.b, &view.options) } else { r.range() };
        if changes.last().is_none_or(|c| c.0.end <= range.start) {
            changes.push((range.clone(), f(&rope.text(range)).into_bytes()));
        }
    }
    let batch = app.edit(v, &changes);
    let regions = before.iter().map(|r| {
        if r.is_empty() {
            return Region::caret(r.b.min(batch.map(r.b, true)));
        }
        let e = batch.edits.iter().find(|e| e.start == r.begin());
        e.map_or(*r, |e| Region::new(e.new_start, e.new_end))
    });
    let s = Selection::new(regions.collect());
    app.set_selection(v, s);
}

fn title_case(s: &str) -> String {
    let mut start = true;
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if start {
            out.extend(c.to_uppercase())
        } else {
            out.extend(c.to_lowercase())
        }
        start = !(c.is_alphanumeric() || c == '\'');
    }
    out
}

fn swap_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_uppercase() { out.extend(c.to_lowercase()) } else { out.extend(c.to_uppercase()) }
    }
    out
}

fn rot13(c: char) -> char {
    let turn = |base: u8| ((c as u8 - base + 13) % 26 + base) as char;
    match c {
        'a'..='z' => turn(b'a'),
        'A'..='Z' => turn(b'A'),
        c => c,
    }
}

fn encode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_ascii() => out.push(c),
            c => out.push_str(&format!("&#{};", c as u32)),
        }
    }
    out
}

pub fn convert_ident(s: &str, kind: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut start = true;
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            start = true;
            continue;
        }
        let before = i.checked_sub(1).map(|i| chars[i]);
        let after_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
        let camel =
            c.is_uppercase() && before.is_some_and(|b| b.is_lowercase() || (b.is_uppercase() && after_lower));
        if start || camel {
            words.push(String::new());
        }
        start = false;
        words.last_mut().expect("pushed above").extend(c.to_lowercase());
    }
    let capital = |w: &String| title_case(w);
    match kind {
        "camel" => {
            let mut it = words.iter();
            it.next().cloned().unwrap_or_default() + &it.map(capital).collect::<String>()
        }
        "pascal" => words.iter().map(capital).collect(),
        "dash" | "kebab" => words.join("-"),
        "screaming_snake" => words.join("_").to_uppercase(),
        _ => words.join("_"),
    }
}
