//! Tables. Each cell is a document of its own.

use super::css::Sides;
use super::markup::Token;
use super::{Boxed, Doc, Flow, Layout, Shape};
use crate::scene::Rect;

/// Cells are measured before they are placed, so tables in tables take longer
/// with each level. Those that are deeper than this are plain text.
pub const DEPTH: usize = 3;

type Attributes<'t> = &'t [(&'t str, &'t str)];

struct Cell<'t> {
    tag: &'t str,
    attrs: Attributes<'t>,
    content: &'t [Token<'t>],
}

struct Row<'t> {
    attrs: Attributes<'t>,
    cells: Vec<Cell<'t>>,
}

/// The first of some tokens that ends a table which began before them.
fn end(tokens: &[Token]) -> usize {
    let mut depth = 1;
    let ends = |t: &Token| {
        match t {
            Token::Open("table", ..) => depth += 1,
            Token::Close("table") => depth -= 1,
            _ => {}
        }
        depth == 0
    };
    tokens.iter().position(ends).unwrap_or(tokens.len())
}

/// Ends of rows and cells may be missing.
fn rows<'t>(tokens: &'t [Token<'t>]) -> Vec<Row<'t>> {
    let mut rows: Vec<Row> = Vec::new();
    let mut i = 0;
    while let Some(t) = tokens.get(i) {
        i += 1;
        match t {
            Token::Open("tr", attrs, _) => rows.push(Row { attrs, cells: vec![] }),
            Token::Open(tag @ ("td" | "th"), attrs, _) => {
                let from = i;
                while let Some(t) = tokens.get(i) {
                    match t {
                        Token::Open("table", ..) => i += 1 + end(&tokens[i + 1..]),
                        Token::Open("tr" | "td" | "th" | "tbody" | "tfoot", ..) => break,
                        Token::Close("tr" | "td" | "th" | "thead" | "tbody" | "tfoot") => break,
                        _ => {}
                    }
                    i += 1;
                }
                i = i.min(tokens.len());
                if rows.is_empty() {
                    rows.push(Row { attrs: &[], cells: vec![] });
                }
                let cell = Cell { tag, attrs, content: &tokens[from..i] };
                rows.last_mut().expect("has one").cells.push(cell);
            }
            _ => {}
        }
    }
    rows
}

/// Shares the room among columns. Those that need less than their part get what
/// they need, and none gets less than its longest word.
fn share(room: f32, wanted: &[f32], least: &[f32]) -> Vec<f32> {
    let mut out: Vec<Option<f32>> = vec![None; wanted.len()];
    loop {
        let taken: f32 = out.iter().flatten().sum();
        let open = out.iter().filter(|w| w.is_none()).count();
        let part = (room - taken) / open.max(1) as f32;
        // Words first, as they leave less for the others.
        let word = |i: &usize| out[*i].is_none() && least[*i] >= part;
        let small = |i: &usize| out[*i].is_none() && wanted[*i] <= part;
        let all = 0..wanted.len();
        match all
            .clone()
            .find(word)
            .map(|i| (i, least[i]))
            .or(all.clone().find(small).map(|i| (i, wanted[i])))
        {
            Some((i, w)) => out[i] = Some(w),
            None => return out.into_iter().map(|w| w.unwrap_or(part)).collect(),
        }
    }
}

impl<'a, 'b> Layout<'a, 'b> {
    /// Places the rows in the table that was opened last, and returns how many
    /// tokens they are.
    pub fn table(&mut self, tokens: &[Token]) -> usize {
        let count = end(tokens);
        let rows = rows(&tokens[..count]);
        let columns = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        let (flow, e) = self.now();
        if columns == 0 || e.look.hidden {
            return count;
        }
        let (left, right, top) = (e.left, e.right, flow.y);
        // What each column would like to have, and what it needs.
        let (mut wanted, mut least) = (vec![0.0f32; columns], vec![0.0f32; columns]);
        let mut lap = (f32::MAX, f32::MAX);
        for r in &rows {
            for (i, c) in r.cells.iter().enumerate() {
                let (doc, s) = self.cell(r, c, right - left, false);
                wanted[i] = wanted[i].max((doc.width + s.inner(1) + s.inner(3)).ceil());
                // Neighbors have a border together.
                lap = (lap.0.min(s.border[1].min(s.border[3])), lap.1.min(s.border[0].min(s.border[2])));
            }
        }
        let room = right - left + lap.0 * (columns - 1) as f32;
        let widths = match wanted.iter().sum::<f32>() > room {
            true => {
                for r in &rows {
                    for (i, c) in r.cells.iter().enumerate() {
                        let (doc, s) = self.cell(r, c, 1.0, false);
                        least[i] = least[i].max((doc.width + s.inner(1) + s.inner(3)).ceil());
                    }
                }
                share(room, &wanted, &least)
            }
            false => wanted,
        };
        let (mut y, mut edge) = (top, left);
        for r in &rows {
            let cells: Vec<_> =
                (r.cells.iter().zip(&widths)).map(|(c, w)| self.cell(r, c, *w, true)).collect();
            let h = cells.iter().map(|(d, s)| d.height + s.inner(0) + s.inner(2)).fold(0.0, f32::max);
            let mut x = left;
            let doc = &mut self.now().0.doc;
            for ((inner, sides), w) in cells.into_iter().zip(&widths) {
                doc.boxes.push(Boxed { x: x + sides.inner(3), y: y + sides.inner(0), doc: inner });
                if sides.is_visible() {
                    doc.shapes.push(Shape { r: Rect::new(x, y, *w, h), right: None, sides });
                }
                x += w - lap.0;
            }
            edge = edge.max(x + lap.0);
            y += h - lap.1;
        }
        let flow = self.now().0;
        flow.y = y + lap.1;
        (flow.end, flow.from) = (flow.y, flow.doc.marks());
        flow.doc.width = flow.doc.width.max(edge + flow.width - right);
        count
    }

    /// Lays out a cell with the width that it has in all, and returns what is
    /// around it as well.
    fn cell(&mut self, row: &Row, cell: &Cell, width: f32, fill: bool) -> (Doc, Sides) {
        let depth = self.stack.len();
        let row = self.element("tr", row.attrs);
        let behind = row.sides.background;
        self.stack.push(row);
        let mut e = self.element(cell.tag, cell.attrs);
        let mut sides = std::mem::take(&mut e.sides);
        sides.background = sides.background.or(behind);
        e.right = (width - sides.inner(1) - sides.inner(3)).max(1.0);
        let flow = Flow { fill, ..Flow::new(self.p, self.base, e.right, true) };
        self.flows.push(flow);
        self.stack.push(e);
        let floor = std::mem::replace(&mut self.floor, depth + 1);
        self.run(cell.content);
        while self.stack.len() > depth + 2 {
            self.close();
        }
        self.stack.truncate(depth);
        self.floor = floor;
        let mut flow = self.flows.pop().expect("was just there");
        flow.finish_if_begun(0.0);
        (flow.done().0, sides)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::markup::tokens;

    #[test]
    fn splits_rows() {
        let t =
            tokens("<thead><tr><th>a<th>b</thead><tr><td>c<table><tr><td>d</table>e</td></tr></table><td>f");
        let n = end(&t);
        assert_eq!(t[n + 1..], tokens("<td>f"));
        let rows = rows(&t[..n]);
        let sizes: Vec<Vec<_>> =
            rows.iter().map(|r| r.cells.iter().map(|c| c.content.len()).collect()).collect();
        assert_eq!(sizes, [vec![1, 1], vec![7]]);
        assert_eq!(super::rows(&tokens("<td>a<table>"))[0].cells.len(), 1);
    }

    #[test]
    fn shares_room() {
        assert_eq!(share(100.0, &[20.0, 200.0, 300.0], &[10.0, 10.0, 10.0]), [20.0, 40.0, 40.0]);
        assert_eq!(share(100.0, &[20.0, 200.0, 300.0], &[10.0, 60.0, 10.0]), [20.0, 60.0, 20.0]);
        assert_eq!(share(100.0, &[200.0, 300.0], &[80.0, 70.0]), [80.0, 70.0]);
    }
}
