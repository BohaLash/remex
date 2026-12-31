//! Text with its file, history and highlighting.

use crate::highlight::Highlighter;
use crate::region::{Region, Selection};
use remex_config::{Map, Value};
use remex_syntax::{ScopeStack, SyntaxSet};
use remex_text::source::Stamp;
use remex_text::{Encoding, FileSource, LineEnding, Metrics, Places, Rope};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BufferId(pub u64);

/// Edits made at once. Ranges refer to the text before all of them, are in
/// order and do not overlap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    pub edits: Vec<BatchEdit>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BatchEdit {
    pub start: usize,
    pub old_end: usize,
    /// Start in the text after the batch.
    pub new_start: usize,
    pub new_end: usize,
    /// Line of the start after the batch, and line breaks removed and added.
    pub line: usize,
    pub removed: usize,
    pub added: usize,
}

impl Batch {
    /// Moves a position across all edits. Called in many places, which would all
    /// get larger.
    #[inline(never)]
    pub fn map(&self, pos: usize, after: bool) -> usize {
        // Edits before the position; one that starts there is not among them.
        let i = self.edits.partition_point(|e| e.start < pos || (e.start == pos && after));
        let Some(e) = i.checked_sub(1).and_then(|i| self.edits.get(i)) else { return pos };
        if pos >= e.old_end {
            pos - e.old_end + e.new_end
        } else if after {
            e.new_end
        } else {
            e.new_start
        }
    }

    #[inline(never)]
    pub fn map_region(&self, r: &Region) -> Region {
        if r.is_empty() {
            return Region::caret(self.map(r.b, true));
        }
        let start = self.map(r.begin(), true);
        r.with_range(start..self.map(r.end(), false).max(start))
    }

    /// The same for a plugin that replaced some text, as Sublime Text does it:
    /// places in the text keep their distance to its end, and who had selected
    /// exactly this text still has.
    pub fn map_replaced(&self, r: &Region) -> Region {
        let [e] = &self.edits[..] else { return self.map_region(r) };
        let at = |p: usize| match p {
            p if p < e.start => p,
            p => (p + e.new_end).saturating_sub(e.old_end).max(e.new_start),
        };
        if r.is_empty() {
            return Region::caret(at(r.b));
        }
        if r.range() == (e.start..e.old_end) {
            return Region::new(e.new_start, e.new_end);
        }
        let start = at(r.begin());
        let end = if r.end() == e.start { e.new_start } else { at(r.end()) };
        r.with_range(start..end)
    }

    pub fn inverse(&self) -> Batch {
        let mut shift = 0isize;
        let edits = self.edits.iter().map(|e| {
            let line = (e.line as isize - shift) as usize;
            shift += e.added as isize - e.removed as isize;
            BatchEdit {
                start: e.new_start,
                old_end: e.new_end,
                new_start: e.start,
                new_end: e.old_end,
                line,
                removed: e.added,
                added: e.removed,
            }
        });
        Batch { edits: edits.collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Whether this one, which came later, only changed text before all that the
    /// other one did.
    fn is_before(&self, other: &Batch) -> bool {
        match (self.edits.last(), other.edits.first()) {
            // Two at the same place would have to keep their order.
            (Some(last), Some(first)) => last.old_end <= first.start && last.start < first.start,
            _ => false,
        }
    }

    /// Several as one, each of which is before the one that came earlier.
    fn join(run: &[Batch]) -> Batch {
        let mut edits = Vec::with_capacity(run.iter().map(|b| b.edits.len()).sum());
        let (mut shift, mut lines) = (0, 0);
        for b in run.iter().rev() {
            // The places in a batch count what is before them in it already.
            let (by, down) = (shift, lines);
            for e in &b.edits {
                shift = by + e.new_end as isize - e.old_end as isize;
                lines += e.added as isize - e.removed as isize;
                edits.push(BatchEdit {
                    new_start: (e.new_start as isize + by) as usize,
                    new_end: (e.new_end as isize + by) as usize,
                    line: (e.line as isize + down) as usize,
                    ..*e
                });
            }
        }
        Batch { edits }
    }

    /// Lines with edits: the first one, and how many line breaks were removed
    /// and added from there on. Those close to each other are one, as following
    /// each edit takes long if there are many.
    pub fn lines(&self) -> impl Iterator<Item = (usize, usize, usize)> {
        let mut edits = self.edits.iter().peekable();
        std::iter::from_fn(move || {
            let e = edits.next()?;
            let (line, mut removed, mut added) = (e.line, e.removed, e.added);
            while let Some(e) = edits.next_if(|e| e.line <= line + added + 3) {
                let gap = e.line - line - added;
                (removed, added) = (removed + gap + e.removed, added + gap + e.added);
            }
            Some((line, removed, added))
        })
    }
}

/// More changes at once than this are told to plugins as one.
const MAX_RECORDED: usize = 1000;

/// One entry of the undo history.
#[derive(Clone)]
pub struct Step {
    before: Rope,
    after: Rope,
    batches: Vec<Batch>,
    pub sel_before: Selection,
    pub sel_after: Selection,
    revisions: (u64, u64),
    pub command: String,
    pub args: Value,
    pub repeat: usize,
    /// Commands after it that changed nothing.
    later: Vec<(String, Value, usize)>,
}

/// How many commands that change nothing are kept for each step.
const KEPT: usize = 32;

struct Group {
    depth: usize,
    before: Rope,
    revision: u64,
    batches: Vec<Batch>,
    selection: Selection,
    command: String,
    args: Value,
}

/// State of a file that stays on disk while it is edited.
pub struct Huge {
    pub source: Arc<FileSource>,
    pub index: HashMap<usize, Metrics>,
    pub cancel: Arc<AtomicBool>,
    /// A line and column to go to once all lines are counted, and where the
    /// view has its caret until then.
    pub wanted: Option<(crate::ViewId, usize, usize, usize)>,
}

impl Huge {
    /// How much of the file was looked through for line breaks, from 0 to 1.
    pub fn progress(&self) -> f32 {
        let blocks = self.source.len().div_ceil(self.source.block_size()).max(1);
        (self.index.len() as f32 / blocks as f32).min(1.0)
    }
}

/// Called with whether the file was saved.
pub type Saved = Box<dyn FnOnce(&mut crate::App, bool)>;

/// A huge file on its way to the disk.
pub struct Saving {
    /// Bytes handled so far.
    pub done: Arc<AtomicUsize>,
    pub(crate) then: Vec<Saved>,
}

pub struct Buffer {
    pub id: BufferId,
    pub rope: Rope,
    pub file: Option<PathBuf>,
    pub name: String,
    /// File state the text was read from or written to.
    pub stamp: Option<Stamp>,
    /// There was no file yet when this was opened.
    pub is_new: bool,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    pub highlighter: Highlighter,
    pub scratch: bool,
    pub read_only: bool,
    /// Its file is being read on another thread.
    pub loading: bool,
    /// The file was deleted or moved away.
    pub missing: bool,
    pub huge: Option<Huge>,
    pub saving: Option<Saving>,
    changes: Vec<Value>,
    /// Settings that come from the syntax and the project.
    pub settings: Arc<Map>,
    pub change_count: u64,
    reference: Reference,
    pub git: crate::git::State,
    /// For the text that was compared with last.
    pub(crate) old_highlighter: Option<(u64, Highlighter)>,
    pub(crate) revision: u64,
    next_revision: u64,
    saved: u64,
    undo: Vec<Step>,
    /// Steps from this one on will become one.
    glue_from: Option<usize>,
    redo: Vec<Step>,
    group: Option<Group>,
    /// Typing goes into the same step until this is cleared.
    mergeable: bool,
    /// Commands before the first step.
    first: Vec<(String, Value, usize)>,
}

/// Texts to compare with, the most wanted first.
#[derive(Default)]
pub struct Reference {
    /// By a plugin.
    pub given: Option<Rope>,
    pub git: Option<Rope>,
    /// What the file has.
    pub file: Option<Rope>,
    /// Another number for every change.
    pub count: u64,
}

impl Reference {
    pub fn text(&self) -> Option<&Rope> {
        self.given.as_ref().or(self.git.as_ref()).or(self.file.as_ref())
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if let Some(h) = &self.huge {
            h.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Buffer {
    pub fn new(id: BufferId, highlighter: Highlighter) -> Buffer {
        Buffer {
            id,
            rope: Rope::new(),
            file: None,
            name: String::new(),
            stamp: None,
            is_new: false,
            encoding: Encoding::Utf8,
            line_ending: LineEnding::Unix,
            highlighter,
            scratch: false,
            read_only: false,
            loading: false,
            missing: false,
            huge: None,
            saving: None,
            changes: vec![],
            settings: Arc::default(),
            change_count: 0,
            reference: Reference::default(),
            git: Default::default(),
            old_highlighter: None,
            revision: 0,
            next_revision: 1,
            saved: 0,
            undo: vec![],
            glue_from: None,
            redo: vec![],
            group: None,
            mergeable: false,
            first: Vec::new(),
        }
    }

    pub fn reference(&self) -> &Reference {
        &self.reference
    }

    pub fn set_reference(&mut self, change: impl FnOnce(&mut Reference)) {
        change(&mut self.reference);
        self.reference.count += 1;
    }

    pub fn syntax(&self) -> &str {
        &self.highlighter.syntax
    }

    pub fn set_syntax(&mut self, set: Arc<SyntaxSet>, meta: Arc<crate::metadata::Metadata>, path: &str) {
        self.highlighter = Highlighter::new(set, meta, path, &self.rope);
    }

    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Replaces the text without a trace in the history.
    pub fn load(&mut self, rope: Rope) {
        self.rope = rope;
        self.changes.clear();
        self.undo.clear();
        self.redo.clear();
        self.change_count += 1;
        self.revision = self.next_revision;
        self.next_revision += 1;
        self.saved = self.revision;
        self.highlighter.reset(&self.rope);
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.close_step();
    }

    /// Makes sure that the next edit does not become part of the last one.
    /// Returns the current revision.
    pub(crate) fn close_step(&mut self) -> u64 {
        self.mergeable = false;
        self.revision
    }

    /// The text of an earlier revision is what the file has now.
    pub(crate) fn mark_saved_at(&mut self, revision: u64) {
        self.saved = revision;
    }

    /// Makes the buffer count as modified, whatever its text.
    pub fn mark_unsaved(&mut self) {
        self.saved = u64::MAX;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Replaces ranges given in ascending order.
    pub fn apply(&mut self, changes: &[(Range<usize>, Vec<u8>)]) -> Batch {
        let mut batch = Batch { edits: Vec::with_capacity(changes.len()) };
        let len = self.rope.len();
        let (mut shift, mut line_shift, mut floor) = (0isize, 0isize, 0);
        let places = Places::new(&self.rope);
        for (range, text) in changes {
            let start = range.start.clamp(floor, len);
            let old_end = range.end.clamp(start, len);
            floor = old_end;
            let first = places.line(start);
            let removed = places.line(old_end).saturating_sub(first);
            let added = remex_text::metrics::count_newlines(text);
            let new_start = (start as isize + shift) as usize;
            batch.edits.push(BatchEdit {
                start,
                old_end,
                new_start,
                new_end: new_start + text.len(),
                line: (first as isize + line_shift) as usize,
                removed,
                added,
            });
            shift += text.len() as isize - (old_end - start) as isize;
            line_shift += added as isize - removed as isize;
        }
        let old = self.rope.clone();
        let mut edits = batch.edits.iter().zip(changes).peekable();
        while let Some((e, (_, text))) = edits.next() {
            // Edits close to each other are one for the rope, which takes much
            // less time if there are many.
            let (mut text, mut end) = (Cow::Borrowed(text), e.old_end);
            while let Some((next, (_, more))) = edits.next_if(|(n, _)| n.start - end < 1000) {
                old.read_into(end..next.start, text.to_mut());
                text.to_mut().extend(more);
                end = next.old_end;
            }
            // Going forward, everything before is final already.
            self.rope.replace(e.new_start..e.new_start + (end - e.start), &text);
        }
        for (line, removed, added) in batch.lines() {
            self.highlighter.edited(line, removed, added);
        }
        self.touched(&batch);
        batch
    }

    fn touched(&mut self, batch: &Batch) {
        self.change_count += 1;
        self.revision = self.next_revision;
        self.next_revision += 1;
        if let Some(g) = &mut self.group {
            g.batches.push(batch.clone());
        }
    }

    /// Starts collecting edits for one undo step. Calls may be nested.
    pub fn begin(&mut self, command: &str, args: &Value, selection: &Selection) {
        match &mut self.group {
            Some(g) => g.depth += 1,
            None => {
                self.group = Some(Group {
                    depth: 1,
                    before: self.rope.clone(),
                    revision: self.revision,
                    batches: vec![],
                    selection: selection.clone(),
                    command: command.to_owned(),
                    args: args.clone(),
                });
            }
        }
    }

    /// Keeps changes that are about to happen, for plugins that follow them.
    /// Many at once are kept as one, as each takes a moment for each plugin.
    pub(crate) fn record(&mut self, changes: &[(Range<usize>, Vec<u8>)]) {
        let rope = self.rope.clone();
        if changes.len() <= MAX_RECORDED {
            return self.record_in(&rope, changes);
        }
        let start = changes[0].0.start;
        let (mut at, mut text) = (start, vec![]);
        for (range, new) in changes {
            rope.read_into(at..range.start.max(at), &mut text);
            text.extend(new);
            at = range.end.max(at);
        }
        self.record_in(&rope, &[(start..at, text)]);
    }

    fn record_in(&mut self, rope: &Rope, changes: &[(Range<usize>, Vec<u8>)]) {
        // Lines may be very long, so none is read again for each change: the last
        // place, the start of its line, and its columns in characters and UTF-16.
        let (mut last, mut start, mut col, mut wide) = (usize::MAX, 0, 0, 0);
        let mut place = |at: usize| {
            if at < last {
                start = rope.line_start(at);
                (last, col, wide) = (start, 0, 0);
            }
            rope.visit(last..at, &mut |bytes| {
                let mut rest = bytes;
                if let Some(i) = bytes.iter().rposition(|b| *b == b'\n') {
                    rest = &bytes[i + 1..];
                    (start, col, wide) = (last + i + 1, 0, 0);
                }
                let chars = rest.iter().filter(|b| **b & 0xC0 != 0x80).count();
                col += chars;
                wide += chars + rest.iter().filter(|b| **b >= 0xF0).count();
                last += bytes.len();
                true
            });
            let numbers = [rope.byte_to_char(at), rope.byte_to_line(at), col, wide, at - start];
            Value::Array(numbers.into_iter().map(Value::from).collect())
        };
        let places: Vec<_> = changes.iter().map(|(r, _)| [place(r.start), place(r.end)]).collect();
        // From the end to the start, so that each is right for the text that
        // the ones before it left.
        for ((range, new), [from, to]) in changes.iter().zip(places).rev() {
            let old = rope.text(range.clone());
            let new = String::from_utf8_lossy(new).into_owned();
            let sizes = [Value::from(old.len()), Value::from(old.encode_utf16().count())];
            let [len8, len16] = sizes;
            self.changes.push(vec![from, to, len8, len16, new.into()].into());
        }
    }

    /// Changes since the last call: places of the start and the end, sizes of
    /// the old text in bytes and in units of UTF-16, and the new text. A
    /// place is position, row, column, and column in UTF-16 and in bytes.
    pub fn take_changes(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.changes)
    }

    /// Is a command changing the text right now?
    pub fn is_in_step(&self) -> bool {
        self.group.is_some()
    }

    /// A command that changed the text: 0 is the last one, negative numbers
    /// are older, and positive ones were undone. With its repetitions. Those
    /// that changed nothing count only with `all`.
    pub fn history(&self, index: i64, all: bool) -> Option<(String, Value, usize)> {
        if all && index <= 0 {
            let of = |s: &Step| (s.command.clone(), s.args.clone(), s.repeat);
            let steps = self.undo.iter().rev();
            let commands = steps.flat_map(|s| s.later.iter().rev().cloned().chain([of(s)]));
            return commands.chain(self.first.iter().rev().cloned()).nth(index.unsigned_abs() as usize);
        }
        let step = match index {
            i if i > 0 => self.redo.iter().rev().nth(i as usize - 1),
            i => self.undo.iter().rev().nth(i.unsigned_abs() as usize),
        }?;
        Some((step.command.clone(), step.args.clone(), step.repeat))
    }

    pub fn end(&mut self, selection: &Selection) {
        let Some(g) = &mut self.group else { return };
        g.depth -= 1;
        if g.depth > 0 {
            return;
        }
        let g = self.group.take().expect("checked above");
        if g.batches.is_empty() {
            // Any other command, such as a cursor movement, ends typing.
            self.mergeable &= matches!(g.command.as_str(), "" | "auto_complete" | "hide_auto_complete");
            self.note(g.command, g.args);
            return;
        }
        self.redo.clear();
        let revisions = (g.revision, self.revision);
        if self.mergeable
            && let Some(last) = self.undo.last_mut()
            && last.command == g.command
            && last.revisions.1 == g.revision
            && last.sel_after == g.selection
            && continues(&last.command, &last.args, &g.args)
        {
            last.after = self.rope.clone();
            last.batches.extend(g.batches);
            last.sel_after = selection.clone();
            last.revisions.1 = revisions.1;
            match (g.command.as_str(), last.args.str("characters"), g.args.str("characters")) {
                // What was typed counts as one text.
                ("insert", Some(a), Some(b)) => {
                    let text = format!("{a}{b}");
                    if let Value::Object(args) = &mut last.args {
                        args.insert("characters", text);
                    }
                }
                _ => last.repeat += 1,
            }
            return;
        }
        self.mergeable = matches!(g.command.as_str(), "insert" | "left_delete" | "right_delete");
        self.undo.push(Step {
            before: g.before,
            after: self.rope.clone(),
            batches: g.batches,
            sel_before: g.selection,
            sel_after: selection.clone(),
            revisions,
            command: g.command,
            args: g.args,
            repeat: 1,
            later: Vec::new(),
        });
    }

    fn note(&mut self, command: String, args: Value) {
        const NEVER: [&str; 4] = ["", "insert", "left_delete", "right_delete"];
        if NEVER.contains(&&*command)
            || matches!(command.as_str(), "undo" | "redo" | "redo_or_repeat" | "soft_undo" | "soft_redo")
        {
            return;
        }
        let list = self.undo.last_mut().map_or(&mut self.first, |s| &mut s.later);
        match list.last_mut() {
            Some(l) if l.0 == command && l.1 == args => l.2 += 1,
            _ => {
                if list.len() == KEPT {
                    list.remove(0);
                }
                list.push((command, args, 1));
            }
        }
    }

    /// Remembers this point of the history for [`Buffer::glue`].
    pub fn mark_for_glue(&mut self, keep_old: bool) {
        if self.glue_from.is_none() || !keep_old {
            self.glue_from = Some(self.undo.len());
        }
        self.mergeable = false;
    }

    pub fn unmark_for_glue(&mut self) {
        self.glue_from = None;
    }

    /// Makes all steps since the mark one.
    pub fn glue(&mut self) {
        let Some(from) = self.glue_from.take().filter(|f| f + 1 < self.undo.len()) else { return };
        let mut steps = self.undo.split_off(from).into_iter();
        let mut all = steps.next().expect("there are two or more");
        let mut commands = vec![Value::Array(vec![all.command.into(), all.args])];
        for s in steps {
            all.after = s.after;
            all.batches.extend(s.batches);
            all.sel_after = s.sel_after;
            all.revisions.1 = s.revisions.1;
            commands.push(Value::Array(vec![s.command.into(), s.args]));
        }
        // Each takes a moment when it is undone, which counts if there are many.
        let runs = all.batches.chunk_by(|a, b| b.is_before(a));
        all.batches = runs.map(Batch::join).collect();
        all.command = "sequence".into();
        all.args = Value::Object([("commands".to_owned(), Value::Array(commands))].into_iter().collect());
        all.repeat = 1;
        self.undo.push(all);
        self.mergeable = false;
    }

    /// Undoes the last step. The batches describe what changed, in order.
    /// The selection that there was comes back when it is done again.
    pub fn undo(&mut self, now: Selection) -> Option<(Vec<Batch>, Selection)> {
        let mut step = self.undo.pop()?;
        step.sel_after = now;
        let batches: Vec<Batch> = step.batches.iter().rev().map(Batch::inverse).collect();
        self.restore(step.before.clone(), &batches, step.revisions.0);
        let selection = step.sel_before.clone();
        self.redo.push(step);
        Some((batches, selection))
    }

    pub fn redo(&mut self) -> Option<(Vec<Batch>, Selection)> {
        let step = self.redo.pop()?;
        let batches = step.batches.clone();
        self.restore(step.after.clone(), &batches, step.revisions.1);
        let selection = step.sel_after.clone();
        self.undo.push(step);
        Some((batches, selection))
    }

    fn restore(&mut self, rope: Rope, batches: &[Batch], revision: u64) {
        self.rope = rope;
        self.apply_index();
        for (line, removed, added) in batches.iter().flat_map(Batch::lines) {
            self.highlighter.edited(line, removed, added);
        }
        self.change_count += 1;
        self.revision = revision;
        self.mergeable = false;
    }

    /// The part of the text before and after some changes that they are in.
    fn changed(before: &Rope, after: &Rope, batches: &[Batch]) -> (Range<usize>, Range<usize>) {
        let (mut start, mut rest, mut len) = (before.len(), before.len(), before.len());
        for edits in batches.iter().map(|b| &b.edits) {
            let (Some(first), Some(last)) = (edits.first(), edits.last()) else { continue };
            (start, rest) = (start.min(first.start), rest.min(len - last.old_end));
            len = len - last.old_end + last.new_end;
        }
        (start..before.len() - rest, start..after.len() - rest)
    }

    /// Keeps what was undone or done again, as one change.
    pub(crate) fn record_batches(&mut self, before: &Rope, batches: &[Batch]) {
        let (old, new) = Buffer::changed(before, &self.rope, batches);
        let text = self.rope.bytes(new);
        self.record_in(before, &[(old, text)]);
    }

    /// Fills in the real line counts of a file that stays on disk.
    pub fn apply_index(&mut self) {
        if let Some(h) = &self.huge
            && !self.rope.is_indexed()
        {
            self.rope.apply_index(&h.index);
        }
    }

    pub fn last_command(&self) -> Option<&Step> {
        self.undo.last()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Scopes at a position. Parses what is missing if that is quick.
    pub fn scope_at(&mut self, at: usize) -> ScopeStack {
        let line = self.rope.byte_to_line(at);
        self.scope_in_line(line, self.rope.line_start(at), at)
    }

    /// The same if its line and where that starts are known.
    pub fn scope_in_line(&mut self, line: usize, start: usize, at: usize) -> ScopeStack {
        self.highlighter.advance(&self.rope, line, Duration::from_millis(50));
        let Some((spans, i)) = self.highlighter.spans(&self.rope, line) else {
            return self.highlighter.root_scope();
        };
        let line = &spans[i];
        let i = line.partition_point(|s| s.end as usize <= at - start);
        match line.get(i).or(line.last()) {
            Some(s) => s.scopes,
            // An empty last line goes on with what is before it.
            None if at > 0 && at == self.rope.len() => self.scope_at(at - 1),
            None => self.highlighter.root_scope(),
        }
    }

    /// Runs of equal scopes in a range, as end positions with their scopes.
    pub fn scopes_in(&mut self, range: Range<usize>) -> Vec<(usize, ScopeStack)> {
        let (first, last) = (self.rope.byte_to_line(range.start), self.rope.byte_to_line(range.end));
        self.highlighter.advance(&self.rope, last, Duration::from_secs(5));
        let mut out: Vec<(usize, ScopeStack)> = Vec::new();
        for line in first..=last {
            let start = self.rope.line_to_byte(line);
            let Some((spans, i)) = self.highlighter.spans(&self.rope, line) else { continue };
            for s in spans[i].iter() {
                let end = start + s.end as usize;
                if end <= range.start {
                    continue;
                }
                match out.last_mut() {
                    Some(last) if last.1 == s.scopes => last.0 = end,
                    _ => out.push((end, s.scopes)),
                }
                if end >= range.end {
                    break;
                }
            }
        }
        if out.is_empty() {
            out.push((range.end, self.highlighter.root_scope()));
        }
        out
    }

    pub fn display_name(&self) -> String {
        match &self.file {
            Some(f) => f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => self.name.clone(),
        }
    }

    /// What tabs and windows show: text without a name goes by its first line.
    pub fn title(&self) -> String {
        let name = self.display_name();
        if !name.is_empty() {
            return name;
        }
        let end = self.rope.line_end(0).min(200);
        let first: String = self.rope.text(0..end).trim().chars().take(40).collect();
        if first.is_empty() { "untitled".into() } else { first }
    }
}

/// Whether typing goes on in the undo step before. The blanks after a word
/// start a new step, together with the next word.
fn continues(command: &str, before: &Value, now: &Value) -> bool {
    if command != "insert" {
        return before == now;
    }
    let text = |v: &Value| v.str("characters").unwrap_or("").to_owned();
    let (a, b) = (text(before), text(now));
    let blank = |c: Option<char>| c.is_some_and(char::is_whitespace);
    !b.contains('\n') && (!blank(b.chars().next()) || blank(a.chars().next_back()))
}
