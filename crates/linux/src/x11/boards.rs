//! Copied and selected text, which one program asks of another.

use super::{Any, Atoms, X11};
use crate::display::Board;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::Event as X;
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, NONE};

/// How long others may take to answer.
const PATIENCE: Duration = Duration::from_millis(1500);
/// What is longer goes in parts.
const PART: usize = 200_000;

pub struct Boards {
    /// Never shown. Owns what is copied.
    pub window: Window,
    clipboard: Option<(String, Timestamp)>,
    selection: Option<(String, Timestamp)>,
    /// Long texts on their way to others.
    sending: Vec<Sending>,
}

struct Sending {
    to: Window,
    property: Atom,
    kind: Atom,
    bytes: Vec<u8>,
    at: usize,
}

impl Boards {
    pub fn new(c: &RustConnection, root: Window) -> Any<Boards> {
        let window = c.generate_id()?;
        let look = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        let class = WindowClass::INPUT_ONLY;
        c.create_window(COPY_DEPTH_FROM_PARENT.into(), window, root, -9, -9, 1, 1, 0, class, 0, &look)?;
        Ok(Boards { window, clipboard: None, selection: None, sending: vec![] })
    }

    fn slot(&mut self, board: Board) -> &mut Option<(String, Timestamp)> {
        match board {
            Board::Clipboard => &mut self.clipboard,
            Board::Selection => &mut self.selection,
        }
    }
}

fn atom(a: &Atoms, board: Board) -> Atom {
    match board {
        Board::Clipboard => a.CLIPBOARD,
        Board::Selection => AtomEnum::PRIMARY.into(),
    }
}

/// Text with one byte for each character.
fn latin(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c as u32).unwrap_or(b'?')).collect()
}

impl X11 {
    /// Handles what others want of the texts.
    pub(super) fn boards_event(&mut self, e: X) -> Option<X> {
        match e {
            X::SelectionRequest(e) => {
                let _ = self.answer(&e);
            }
            X::SelectionClear(e) if e.owner == self.boards.window => {
                for board in [Board::Clipboard, Board::Selection] {
                    if atom(&self.a, board) == e.selection {
                        *self.boards.slot(board) = None;
                    }
                }
            }
            X::PropertyNotify(p)
                if p.state == Property::DELETE
                    && self.boards.sending.iter().any(|s| s.to == p.window && s.property == p.atom) =>
            {
                self.send_part(p.window, p.atom);
            }
            e => return Some(e),
        }
        None
    }

    fn send_part(&mut self, to: Window, property: Atom) {
        let all = &mut self.boards.sending;
        let Some(n) = all.iter().position(|s| s.to == to && s.property == property) else { return };
        let s = &mut all[n];
        let end = (s.at + PART).min(s.bytes.len());
        let part = &s.bytes[s.at..end];
        let _ = self.c.change_property8(PropMode::REPLACE, to, property, s.kind, part);
        // An empty part tells that it was the last one.
        if part.is_empty() {
            all.remove(n);
            if !self.windows.iter().any(|w| w.x == to) {
                let none = ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT);
                let _ = self.c.change_window_attributes(to, &none);
            }
        } else {
            s.at = end;
        }
        let _ = self.c.flush();
    }

    /// The content in a format that another program asks for.
    fn content(&self, selection: Atom, target: Atom) -> Option<(Atom, Vec<u8>)> {
        let a = &self.a;
        let of = |e: AtomEnum| u32::from(e);
        let own = if selection == a.CLIPBOARD {
            &self.boards.clipboard
        } else if selection == of(AtomEnum::PRIMARY) {
            &self.boards.selection
        } else {
            return self.drag_content(selection, target);
        };
        let (text, time) = own.as_ref()?;
        let list = |v: &[u32]| v.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>();
        let texts = [a.UTF8_STRING, a.TEXT_PLAIN_UTF8, a.TEXT_PLAIN, of(AtomEnum::STRING), a.TEXT];
        if target == a.TARGETS {
            let all = [&[a.TARGETS, a.TIMESTAMP, a.MULTIPLE, a.SAVE_TARGETS][..], &texts].concat();
            return Some((of(AtomEnum::ATOM), list(&all)));
        }
        if target == a.TIMESTAMP {
            return Some((of(AtomEnum::INTEGER), list(&[*time])));
        }
        if target == a.SAVE_TARGETS {
            return Some((NONE, vec![]));
        }
        if target == of(AtomEnum::STRING) {
            return Some((target, latin(text)));
        }
        let kind = if target == a.TEXT { a.UTF8_STRING } else { target };
        texts.contains(&target).then(|| (kind, text.clone().into_bytes()))
    }

    /// Writes the content where another program looks for it.
    fn provide(&mut self, to: Window, property: Atom, selection: Atom, target: Atom) -> Any<bool> {
        let Some((kind, bytes)) = self.content(selection, target) else { return Ok(false) };
        let wide = kind == u32::from(AtomEnum::ATOM) || kind == u32::from(AtomEnum::INTEGER);
        if bytes.len() > PART {
            let watch = EventMask::PROPERTY_CHANGE;
            self.c.change_window_attributes(to, &ChangeWindowAttributesAux::new().event_mask(watch))?;
            let len = [bytes.len() as u32];
            self.c.change_property32(PropMode::REPLACE, to, property, self.a.INCR, &len)?;
            self.boards.sending.retain(|s| s.to != to || s.property != property);
            self.boards.sending.push(Sending { to, property, kind, bytes, at: 0 });
        } else if wide {
            let n = bytes.len() as u32 / 4;
            self.c.change_property(PropMode::REPLACE, to, property, kind, 32, n, &bytes)?;
        } else {
            self.c.change_property8(PropMode::REPLACE, to, property, kind, &bytes)?;
        }
        Ok(true)
    }

    fn answer(&mut self, e: &SelectionRequestEvent) -> Any {
        // Very old programs leave the property out.
        let property = if e.property == NONE { e.target } else { e.property };
        let done = if e.target == self.a.MULTIPLE {
            let get = self.c.get_property(false, e.requestor, property, self.a.ATOM_PAIR, 0, 1024)?;
            let mut pairs: Vec<u32> = get.reply()?.value32().map_or(vec![], |v| v.collect());
            for pair in pairs.as_chunks_mut::<2>().0 {
                if !self.provide(e.requestor, pair[1], e.selection, pair[0])? {
                    pair[1] = NONE;
                }
            }
            self.c.change_property32(PropMode::REPLACE, e.requestor, property, self.a.ATOM_PAIR, &pairs)?;
            true
        } else {
            self.provide(e.requestor, property, e.selection, e.target)?
        };
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if done { property } else { NONE },
        };
        self.c.send_event(false, e.requestor, EventMask::NO_EVENT, answer)?;
        self.c.flush()?;
        Ok(())
    }

    /// Asks the owner of a selection for its content.
    pub(super) fn fetch(&mut self, selection: Atom, target: Atom, time: Timestamp) -> Option<Vec<u8>> {
        let (window, property) = (self.boards.window, self.a.REMEX_SELECTION);
        self.c.delete_property(window, property).ok()?;
        self.c.convert_selection(window, selection, target, property, time).ok()?;
        let found = self.wait(PATIENCE, |e| {
            matches!(e, X::SelectionNotify(n)
                if n.requestor == window && n.selection == selection && n.target == target)
        })?;
        let X::SelectionNotify(n) = found else { return None };
        if n.property == NONE {
            return None;
        }
        let take = |x: &X11| {
            let get = x.c.get_property(true, window, property, AtomEnum::ANY, 0, u32::MAX / 4);
            get.ok()?.reply().ok()
        };
        let first = take(self)?;
        if first.type_ != self.a.INCR {
            return Some(first.value);
        }
        let mut all = vec![];
        loop {
            // The next part comes when the last one was taken.
            self.wait(PATIENCE, |e| {
                matches!(e, X::PropertyNotify(p)
                    if p.window == window && p.atom == property && p.state == Property::NEW_VALUE)
            })?;
            let part = take(self)?.value;
            if part.is_empty() {
                return Some(all);
            }
            all.extend(part);
        }
    }

    pub(super) fn read_board(&mut self, board: Board) -> Option<String> {
        if let Some((text, _)) = self.boards.slot(board) {
            return Some(text.clone());
        }
        let selection = atom(&self.a, board);
        let owner = self.c.get_selection_owner(selection).ok()?.reply().ok()?.owner;
        if owner == NONE {
            return None;
        }
        let (time, start) = (self.time, std::time::Instant::now());
        if let Some(bytes) = self.fetch(selection, self.a.UTF8_STRING, time) {
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        if start.elapsed() >= PATIENCE {
            return None;
        }
        let bytes = self.fetch(selection, AtomEnum::STRING.into(), time)?;
        Some(bytes.into_iter().map(char::from).collect())
    }

    pub(super) fn own_board(&mut self, board: Board, text: &str) {
        let (selection, time) = (atom(&self.a, board), self.time);
        *self.boards.slot(board) = Some((text.to_owned(), time));
        let window = self.boards.window;
        let _ = self.c.set_selection_owner(window, selection, time);
        // Somebody else may have copied at a later time than our last event.
        let owner = self.c.get_selection_owner(selection).ok().and_then(|c| c.reply().ok());
        if owner.is_some_and(|o| o.owner != window) {
            let _ = self.c.set_selection_owner(window, selection, x11rb::CURRENT_TIME);
        }
        let _ = self.c.flush();
    }

    /// Asks the desktop to keep what was copied, as it would be gone with this
    /// program.
    pub(super) fn save_boards(&mut self) {
        let manager = self.a.CLIPBOARD_MANAGER;
        if self.boards.clipboard.is_none() {
            return;
        }
        let owner = self.c.get_selection_owner(manager).ok().and_then(|c| c.reply().ok());
        if owner.is_none_or(|o| o.owner == NONE) {
            return;
        }
        let window = self.boards.window;
        let _ = self.c.delete_property(window, self.a.REMEX_SELECTION);
        let (what, to) = (self.a.SAVE_TARGETS, self.a.REMEX_SELECTION);
        let _ = self.c.convert_selection(window, manager, what, to, self.time);
        self.wait(Duration::from_secs(1), |e| matches!(e, X::SelectionNotify(n) if n.selection == manager));
    }
}
