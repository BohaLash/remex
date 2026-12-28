//! Text that an input method is still composing.

use crate::app::App;
use crate::region::{Region, Selection};
use crate::view::{RegionSet, ViewId, region_flags};
use remex_config::Value;
use std::ops::Range;

const KEY: &str = "ime.marked";

impl App {
    /// Shows unfinished text at the carets, instead of what was there before.
    /// `selected` is a range inside of it.
    pub fn compose(&mut self, v: ViewId, text: &str, selected: Range<usize>) {
        if self.buffer(v).read_only {
            return;
        }
        let selection = self.view(v).selection.clone();
        let old: Vec<Range<usize>> = match self.view(v).regions.get(KEY) {
            Some(m) => m.regions.iter().map(Region::range).collect(),
            None => selection.iter().map(Region::range).collect(),
        };
        let changes: Vec<_> = old.iter().map(|r| (r.clone(), text.as_bytes().to_vec())).collect();
        self.buffer_mut(v).begin("compose", &Value::Null, &selection);
        if self.edit(v, &changes).is_empty() {
            return self.buffer_mut(v).end(&selection);
        }
        let (mut shift, mut marked, mut carets) = (0isize, vec![], vec![]);
        for r in &old {
            let start = (r.start as isize + shift) as usize;
            marked.push(Region::new(start, start + text.len()));
            carets.push(Region::new(start + selected.start, start + selected.end));
            shift += text.len() as isize - r.len() as isize;
        }
        self.set_selection(v, Selection::new(carets));
        let after = self.view(v).selection.clone();
        self.buffer_mut(v).end(&after);
        if text.is_empty() {
            self.view_mut(v).regions.remove(KEY);
        } else {
            let flags = region_flags::DRAW_NO_FILL
                | region_flags::DRAW_NO_OUTLINE
                | region_flags::DRAW_SOLID_UNDERLINE;
            let set = RegionSet { regions: marked, scope: "string".into(), flags, ..Default::default() };
            self.view_mut(v).regions.insert(KEY.into(), set);
        }
        self.redraw = true;
    }

    /// The text being composed, by the last caret.
    pub fn composing(&self, v: ViewId) -> Option<Range<usize>> {
        self.view(v).regions.get(KEY)?.regions.last().map(Region::range)
    }

    /// Keeps composed text as it is.
    pub fn end_composing(&mut self, v: ViewId) {
        self.view_mut(v).regions.remove(KEY);
        self.redraw = true;
    }
}
