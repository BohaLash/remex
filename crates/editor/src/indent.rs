//! Automatic indentation, by the rules that packages have for their languages.

use crate::app::App;
use crate::cmd_lines::selected_lines;
use crate::cmd_text::Changes;
use crate::motion as m;
use crate::region::{Region, Selection};
use crate::view::{Options, ViewId};
use remex_syntax::{ScopeStack, scope_names};
use remex_text::Rope;
use std::collections::HashMap;

/// Longer lines are not looked at.
const MAX_LINE: usize = 64 * 1024;
/// How many lines above a closing bracket its other half is looked for.
const REACH: usize = 5000;

/// Finds out how deep lines belong. Lines are known by where they start.
struct Indenter<'a> {
    app: &'a mut App,
    v: ViewId,
    rope: Rope,
    o: Options,
    /// Lines that get another indentation.
    new: HashMap<usize, String>,
    /// The line above that counts for each one.
    above: HashMap<usize, Option<usize>>,
}

impl Indenter<'_> {
    fn new(app: &mut App, v: ViewId) -> Indenter<'_> {
        let (rope, o) = (app.rope(v), app.view(v).options.clone());
        Indenter { app, v, rope, o, new: HashMap::new(), above: HashMap::new() }
    }

    fn text(&self, line: usize) -> String {
        self.rope.text(line..self.rope.line_end(line).min(line + MAX_LINE))
    }

    fn blanks(&self, line: usize) -> String {
        let old = || self.rope.text(line..m::first_non_blank(&self.rope, line));
        self.new.get(&line).cloned().unwrap_or_else(old)
    }

    fn scopes(&mut self, at: usize) -> ScopeStack {
        self.app.buffer_mut(self.v).scope_at(at)
    }

    /// The scopes that decide about a line are those at its end.
    fn scopes_of(&mut self, line: usize) -> ScopeStack {
        self.scopes(self.rope.line_end(line))
    }

    /// Patterns are for lines from their start on.
    fn matches(&self, key: &str, scopes: ScopeStack, text: &str) -> bool {
        self.app
            .prefs
            .metadata
            .regex(key, scopes)
            .is_some_and(|re| re.find(text).is_some_and(|m| m.start() == 0))
    }

    fn flag(&self, key: &str, scopes: ScopeStack) -> bool {
        self.app.prefs.metadata.flag(key, scopes).unwrap_or(false)
    }

    /// Is this a line that others do not follow?
    fn is_passed(&self, scopes: ScopeStack, text: &str) -> bool {
        self.matches("unIndentedLinePattern", scopes, text)
    }

    /// Is this a line that stays as it is, such as one of a comment?
    fn is_left_out(&mut self, line: usize, text: &str) -> bool {
        let (start, end) = (self.scopes(line), self.scopes_of(line));
        self.flag("preserveIndent", end) || self.is_passed(end, text) || self.is_passed(start, text)
    }

    /// The closest line above that others follow.
    fn above(&mut self, line: usize) -> Option<usize> {
        let mut passed = vec![line];
        let found = loop {
            let last = passed[passed.len() - 1];
            if let Some(known) = self.above.get(&last) {
                break *known;
            }
            let Some(start) = previous_line(&self.rope, last) else { break None };
            let (scopes, text) = (self.scopes_of(start), self.text(start));
            if !self.is_passed(scopes, &text) {
                break Some(start);
            }
            passed.push(start);
        };
        self.above.extend(passed.into_iter().map(|l| (l, found)));
        found
    }

    /// How many brackets of a line are closed or opened without their other
    /// half, of those that the language indents by.
    fn open_brackets(&mut self, line: usize, text: &str) -> (usize, usize) {
        if !text.bytes().any(|b| b"()[]".contains(&b)) {
            return (0, 0);
        }
        let scopes = self.scopes_of(line);
        let (round, square) = (self.flag("indentParens", scopes), self.flag("indentSquareBrackets", scopes));
        let (mut closed, mut open) = (0, 0);
        for (i, c) in text.bytes().enumerate() {
            let opens = matches!(c, b'(' | b'[');
            if !(round && matches!(c, b'(' | b')') || square && matches!(c, b'[' | b']')) {
                continue;
            }
            let names = scope_names(self.scopes(line + i));
            if names.iter().any(|n| n.starts_with("string") || n.starts_with("comment")) {
                continue;
            }
            match opens {
                true => open += 1,
                false if open > 0 => open -= 1,
                false => closed += 1,
            }
        }
        (closed, open)
    }

    /// The line where the brackets were opened that are closed in this one.
    fn opened_at(&mut self, line: usize, mut closed: usize) -> usize {
        let (mut at, mut found) = (line, line);
        for _ in 0..REACH {
            let Some(above) = previous_line(&self.rope, at) else { break };
            at = above;
            let text = self.text(at);
            let (more, open) = self.open_brackets(at, &text);
            if open >= closed {
                return at;
            }
            if open > 0 {
                found = at;
            }
            closed = closed - open + more;
        }
        found
    }

    fn closes(&mut self, line: usize, text: &str) -> bool {
        let scopes = self.scopes_of(line);
        self.matches("decreaseIndentPattern", scopes, text)
    }

    /// The line whose statement goes on in this one, by its brackets.
    fn begin_of(&mut self, line: usize) -> usize {
        let text = self.text(line);
        let (closed, _) = self.open_brackets(line, &text);
        if closed > 0 { self.opened_at(line, closed) } else { line }
    }

    /// Is only the next line deeper than a line, and not a block?
    fn opens_one(&mut self, line: usize) -> bool {
        let (scopes, text) = (self.scopes_of(line), self.text(line));
        self.matches("bracketIndentNextLinePattern", scopes, &text)
            && !self.matches("increaseIndentPattern", scopes, &text)
    }

    /// The indentation for a line that would have this text.
    fn expected(&mut self, line: usize, text: &str) -> String {
        let Some(above) = self.above(line) else { return String::new() };
        let own = self.scopes_of(line);
        let (scopes, before) = (self.scopes_of(above), self.text(above));
        let (_, open) = self.open_brackets(above, &before);
        let mut base = self.begin_of(above);
        let mut levels = 0;
        if open > 0 || self.matches("increaseIndentPattern", scopes, &before) {
            levels = 1;
        } else if self.opens_one(above) || base != above && self.opens_one(base) {
            let block = text.trim_start().starts_with('{')
                || self.matches("disableIndentNextLinePattern", own, text)
                || self.matches("decreaseIndentPattern", own, text);
            levels = i32::from(!block);
        } else if !before.trim_start().starts_with('{')
            && let Some(first) = self.above(base)
        {
            // The line before was indented for itself only.
            let first_base = self.begin_of(first);
            let text = self.text(first);
            let (_, open) = self.open_brackets(first, &text);
            if open == 0 && self.opens_one(first) || first_base != first && self.opens_one(first_base) {
                let columns = |line| m::indent_columns(&self.blanks(line), self.o.tab_size);
                if columns(first_base) < columns(base) {
                    base = first_base;
                }
            }
        }
        levels -= i32::from(self.matches("decreaseIndentPattern", own, text));
        let blanks = self.blanks(base);
        match levels {
            1 => deeper(blanks, &self.o),
            0 => blanks,
            _ => less_deep(blanks, &self.o),
        }
    }

    /// The indentation for a line that was just broken off another one, which
    /// begins with these blanks.
    fn of_new_line(&mut self, line: usize, before: &str) -> String {
        let text = self.text(line);
        // The last line of a text has the scopes of what is before it.
        let ended = line == self.rope.len()
            && scope_names(self.scopes(line)).iter().any(|n| n.starts_with("comment.line"));
        let some = if text.trim().is_empty() { "x" } else { &text };
        // Inside of a comment, for example.
        if !ended && self.is_left_out(line, some) {
            return before.to_owned();
        }
        let want = self.expected(line, &text);
        // As deep as the line before means with the same characters.
        let columns = |blanks: &str| m::indent_columns(blanks, self.o.tab_size);
        if columns(&want) == columns(before) { before.to_owned() } else { want }
    }
}

fn deeper(mut blanks: String, o: &Options) -> String {
    if o.spaces {
        let columns = m::indent_columns(&blanks, o.tab_size);
        blanks.push_str(&" ".repeat(o.tab_size - columns % o.tab_size));
    } else {
        blanks.push('\t');
    }
    blanks
}

fn less_deep(mut blanks: String, o: &Options) -> String {
    let columns = m::indent_columns(&blanks, o.tab_size);
    if blanks.pop() == Some(' ') {
        for _ in 1..(columns - 1) % o.tab_size + 1 {
            if !blanks.ends_with(' ') {
                break;
            }
            blanks.pop();
        }
    }
    blanks
}

/// The closest line above that is not blank.
fn previous_line(rope: &Rope, line: usize) -> Option<usize> {
    let mut end = line.checked_sub(1)?;
    loop {
        let start = rope.line_start(end);
        if !rope.text(start..end.min(start + 4096)).trim().is_empty() {
            return Some(start);
        }
        end = start.checked_sub(1)?;
    }
}

pub fn new_line(app: &mut App, v: ViewId) {
    let rope = app.rope(v);
    let view = app.view(v);
    let s = view.selection.clone();
    let auto = view.settings.bool("auto_indent", true);
    let smart = view.settings.bool("smart_indent", true);
    let trim = view.settings.bool("trim_automatic_white_space", true);
    let made = view.made_lines.clone();
    // A file that stays on disk keeps its own line breaks.
    let b = app.buffer(v);
    let crlf = b.huge.is_some() && b.line_ending == remex_text::LineEnding::Windows;
    let mut changes: Changes = Vec::with_capacity(s.len());
    // What each line begins with that is broken, if there is more in it.
    let mut before: Vec<(String, bool)> = Vec::with_capacity(s.len());
    for r in s.iter() {
        let start = rope.line_start(r.begin());
        let first = m::first_non_blank(&rope, start).min(r.begin());
        let blanks = if auto && first - start < MAX_LINE { rope.text(start..first) } else { String::new() };
        let blank = first == r.begin();
        let mut range = r.range();
        // Blanks that came by themselves go as well.
        if trim && blank && r.is_empty() && made.contains(&start) {
            range.start = start;
        }
        if changes.last().is_none_or(|c| c.0.end <= range.start) {
            let copied = !auto || !smart || blank || r.begin() - start > MAX_LINE;
            let line = if crlf { "\r\n" } else { "\n" };
            let text = if copied { format!("{line}{blanks}") } else { line.to_owned() };
            changes.push((range, text.into_bytes()));
            before.push((blanks, copied));
        }
    }
    let batch = app.edit(v, &changes);
    if batch.is_empty() {
        return;
    }
    let mut carets: Vec<usize> = batch.edits.iter().map(|e| e.new_end).collect();
    if before.iter().any(|b| !b.1) {
        let mut indenter = Indenter::new(app, v);
        let mut changes: Changes = Vec::with_capacity(carets.len());
        for (at, (blanks, copied)) in carets.iter().zip(before) {
            let text = if copied { String::new() } else { indenter.of_new_line(*at, &blanks) };
            indenter.new.insert(*at, text.clone());
            changes.push((*at..*at, text.into_bytes()));
        }
        let mut more = 0;
        for (at, c) in carets.iter_mut().zip(&changes) {
            more += c.1.len();
            *at += more;
        }
        app.edit(v, &changes);
    }
    app.select(v, carets.into_iter().map(Region::caret).collect());
    if auto {
        let rope = app.rope(v);
        let view = app.view_mut(v);
        view.made_lines = view.selection.iter().take(100).map(|r| rope.line_start(r.b)).collect();
    }
}

/// Inserts several lines and indents the new ones like those before them, in
/// addition to the blanks that they begin with.
pub fn insert_lines(app: &mut App, v: ViewId, text: &str) {
    let batch = {
        let rope = app.rope(v);
        let view = app.view(v);
        let trim = view.settings.bool("trim_automatic_white_space", true) && text.starts_with('\n');
        let made = &view.made_lines;
        let changes = view.selection.iter().map(|r| {
            let start = rope.line_start(r.begin());
            let blank = m::first_non_blank(&rope, start) >= r.begin();
            let goes = trim && blank && r.is_empty() && made.contains(&start);
            // Tabs at the start of lines reach as far as the indentation says.
            let text = match text.contains("\n\t") {
                true => text.to_owned(),
                false => crate::api::without_tabs(app, v, &rope, r.begin(), text),
            };
            (if goes { start..r.end() } else { r.range() }, text)
        });
        let changes: Changes = changes.map(|(r, t)| (r, t.into_bytes())).collect();
        app.edit(v, &changes)
    };
    if batch.is_empty() {
        return;
    }
    let mut changes: Changes = Vec::new();
    let mut indenter = Indenter::new(app, v);
    let rope = indenter.rope.clone();
    for e in &batch.edits {
        let mut line = rope.line_start(e.new_start);
        // After nothing but blanks, a new line gets the same.
        let end = rope.line_end(line);
        let mut copied = (m::first_non_blank(&rope, line) >= end).then(|| rope.text(line..end));
        loop {
            let before = indenter.blanks(line);
            line = rope.line_end(line) + 1;
            if line > e.new_end {
                break;
            }
            // The caret stays in front of blanks that followed it.
            let first = m::first_non_blank(&rope, line).min(e.new_end);
            if first == rope.line_end(line) && line < rope.line_start(e.new_end) {
                continue;
            }
            // With only comments above there is nothing else to go by.
            let blanks = match (&copied, indenter.above(line)) {
                (Some(blanks), _) => blanks.clone(),
                (None, Some(_)) => indenter.of_new_line(line, &before),
                (None, None) => before,
            };
            let mut all = format!("{blanks}{}", rope.text(line..first));
            if indenter.o.spaces {
                all = " ".repeat(m::indent_columns(&all, indenter.o.tab_size));
            }
            indenter.new.insert(line, all.clone());
            changes.push((line..first, all.into_bytes()));
            copied = None;
        }
    }
    let more = app.edit(v, &changes);
    app.select(v, batch.edits.iter().map(|e| Region::caret(more.map(e.new_end, true))).collect());
    if text.ends_with('\n') {
        let rope = app.rope(v);
        let view = app.view_mut(v);
        view.made_lines = view.selection.iter().take(100).map(|r| rope.line_start(r.b)).collect();
    }
}

/// Moves a closing bracket or keyword back when it was just completed on a
/// line that was indented by itself.
pub fn after_insert(app: &mut App, v: ViewId, text: &str) {
    let view = app.view(v);
    if text.len() > 4 || view.made_lines.is_empty() || view.is_widget() {
        return;
    }
    if !view.settings.bool("smart_indent", true) || !view.settings.bool("auto_indent", true) {
        return;
    }
    let (s, made, o) = (view.selection.clone(), view.made_lines.clone(), view.options.clone());
    let rope = app.rope(v);
    let mut changes: Changes = Vec::new();
    let mut indenter = Indenter::new(app, v);
    for r in s.iter().filter(|r| r.is_empty()) {
        let start = rope.line_start(r.b);
        if !made.contains(&start) || r.b - start > 1000 || r.b < start + text.len() {
            continue;
        }
        let line = rope.text(start..rope.line_end(r.b).min(start + 2000));
        let col = r.b - start;
        // Only while the line is as deep as its text wants without that.
        let was = line.get(..col - text.len()).unwrap_or("");
        let was = if was.trim().is_empty() { "" } else { was };
        let want = indenter.expected(start, &line);
        let columns = |text: &str| m::indent_columns(text, o.tab_size);
        let new = want != indenter.expected(start, was) || indenter.closes(start, &line);
        if new
            && columns(&want) < columns(&line)
            && columns(&line) <= columns(&deeper(want.clone(), &o))
            && changes.last().is_none_or(|c| c.0.end < start)
        {
            changes.push((start..m::first_non_blank(&rope, start), want.into_bytes()));
        }
    }
    if !changes.is_empty() {
        app.edit(v, &changes);
    }
}

/// Gives lines the indentation that fits those before. With `force`, carets
/// get at least one level, so that Tab always does something.
/// Without `single` and a selection it does this for the whole text.
pub fn reindent(app: &mut App, v: ViewId, force: bool, single: bool) {
    let s = app.view(v).selection.clone();
    let mut indenter = Indenter::new(app, v);
    let o = indenter.o.clone();
    let rope = indenter.rope.clone();
    let whole = !single && !s.has_text();
    let all = Selection::new(vec![Region::new(0, rope.len())]);
    let least = if force && single && !s.has_text() { o.tab_size } else { 0 };
    let mut changes: Changes = Vec::new();
    for start in selected_lines(&rope, if whole { &all } else { &s }) {
        let first = m::first_non_blank(&rope, start);
        let text = indenter.text(start);
        if first == rope.line_end(start) {
            // Empty lines get their indentation only for a caret.
            if first == start && (s.has_text() || whole || start == 0 && least == 0) {
                continue;
            }
        } else if indenter.is_left_out(start, &text) {
            continue;
        }
        // There is nothing to go by for the first line.
        if start == 0 && !text.is_empty() {
            continue;
        }
        let mut want = indenter.expected(start, &text);
        if m::indent_columns(&want, o.tab_size) < least {
            want = m::indent_text(least, &o);
        }
        if m::indent_columns(&want, o.tab_size) != m::indent_columns(&text, o.tab_size) {
            indenter.new.insert(start, want.clone());
            changes.push((start..first, want.into_bytes()));
        }
    }
    if !changes.is_empty() {
        let batch = app.edit(v, &changes);
        // Carets in or before the indentation go after it.
        let to = |at: usize| match batch.edits.iter().find(|e| (e.start..=e.old_end).contains(&at)) {
            Some(e) => e.new_end,
            None => batch.map(at, true),
        };
        app.set_selection(
            v,
            s.map(|r| match r.is_empty() {
                true => Region::caret(to(r.b)),
                false => r.with_range(batch.map(r.begin(), false)..batch.map(r.end(), true)),
            }),
        );
    }
}
