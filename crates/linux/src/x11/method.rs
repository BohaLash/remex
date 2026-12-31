//! Input methods, with which people write Chinese, Japanese and many other
//! languages.

use super::X11;
use crate::display::Event;
use remex_editor::WindowId;
use remex_ui::Rect;
use std::rc::Rc;
use x11rb::protocol::Event as X;
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::X11Error;
use xim::x11rb::X11rbClient;
use xim::{
    AHashMap, AttributeName, Client, ClientError, ClientHandler, CommitData, Feedback, ForwardEventFlag,
    InputStyle, PreeditDrawStatus, Request,
};

type Server = X11rbClient<Rc<RustConnection>>;
type Done = Result<(), ClientError>;

pub struct Method {
    client: Server,
    state: State,
}

/// What the server told, and what is not handled yet.
#[derive(Default)]
struct State {
    im: u16,
    /// For the window that has the keys.
    ic: Option<u16>,
    ready: bool,
    window: Window,
    asked_for: Window,
    caret: (i16, i16),
    composed: Vec<char>,
    out: Vec<Said>,
}

enum Said {
    Key(KeyPressEvent),
    Text(String),
    Composed(String, usize),
}

impl State {
    /// Asks for a context of the window, after the old one is gone.
    fn create(&mut self, client: &mut Server) -> Done {
        if !self.ready || self.window == 0 || self.asked_for == self.window {
            return Ok(());
        }
        if let Some(ic) = self.ic.take() {
            client.destroy_ic(self.im, ic)?;
        }
        self.asked_for = self.window;
        let caret = xim::Point { x: self.caret.0, y: self.caret.1 };
        let wanted = client
            .build_ic_attributes()
            .push(AttributeName::InputStyle, InputStyle::PREEDIT_CALLBACKS | InputStyle::STATUS_NOTHING)
            .push(AttributeName::ClientWindow, self.window)
            .push(AttributeName::FocusWindow, self.window)
            .nested_list(AttributeName::PreeditAttributes, |b| {
                b.push(AttributeName::SpotLocation, caret);
            })
            .build();
        client.create_ic(self.im, wanted)
    }

    fn compose(&mut self, text: Vec<char>, caret: usize) {
        if self.composed.is_empty() && text.is_empty() {
            return;
        }
        let before = text.iter().take(caret).map(|c| c.len_utf8()).sum();
        self.out.push(Said::Composed(text.iter().collect(), before));
        self.composed = text;
    }
}

impl ClientHandler<Server> for State {
    fn handle_connect(&mut self, client: &mut Server) -> Done {
        client.open(&std::env::var("LANG").unwrap_or("en_US.UTF-8".into()))
    }

    fn handle_open(&mut self, client: &mut Server, im: u16) -> Done {
        self.im = im;
        client.get_im_values(im, &[AttributeName::QueryInputStyle])
    }

    fn handle_get_im_values(
        &mut self,
        client: &mut Server,
        _: u16,
        _: AHashMap<AttributeName, Vec<u8>>,
    ) -> Done {
        self.ready = true;
        self.create(client)
    }

    fn handle_create_ic(&mut self, client: &mut Server, im: u16, ic: u16) -> Done {
        if self.asked_for != self.window {
            client.destroy_ic(im, ic)?;
            return self.create(client);
        }
        self.ic = Some(ic);
        client.set_focus(im, ic)
    }

    fn handle_commit(&mut self, _: &mut Server, _: u16, _: u16, text: &str) -> Done {
        self.compose(vec![], 0);
        self.out.push(Said::Text(text.to_owned()));
        Ok(())
    }

    fn handle_forward_event(
        &mut self,
        _: &mut Server,
        _: u16,
        _: u16,
        _: ForwardEventFlag,
        e: KeyPressEvent,
    ) -> Done {
        if e.response_type & 0x7F == KEY_PRESS_EVENT {
            self.out.push(Said::Key(e));
        }
        Ok(())
    }

    fn handle_preedit_draw(
        &mut self,
        _: &mut Server,
        _: u16,
        _: u16,
        caret: i32,
        first: i32,
        len: i32,
        _: PreeditDrawStatus,
        text: &str,
        _: Vec<Feedback>,
    ) -> Done {
        let mut all = self.composed.clone();
        let first = (first.max(0) as usize).min(all.len());
        let end = (first + len.max(0) as usize).min(all.len());
        all.splice(first..end, text.chars());
        self.compose(all, caret.max(0) as usize);
        Ok(())
    }

    fn handle_preedit_done(&mut self, _: &mut Server, _: u16, _: u16) -> Done {
        self.compose(vec![], 0);
        Ok(())
    }
}

/// Can the text in a message be read? The library ends the program otherwise.
fn is_readable(bytes: &[u8]) -> bool {
    let good = |text: &[u8]| xim_ctext::compound_text_to_utf8(text).is_ok();
    match xim::read(bytes) {
        Ok(Request::Commit { data: CommitData::Chars { commited, .. }, .. }) => good(&commited),
        Ok(Request::PreeditDraw { preedit_string, .. }) => good(&preedit_string),
        Ok(_) => true,
        Err(_) => false,
    }
}

impl X11 {
    fn start_method(&mut self) {
        self.asked_method = true;
        // Most people have none.
        let name = std::env::var("XMODIFIERS").unwrap_or_default();
        if name.strip_prefix("@im=").is_none_or(|n| n.is_empty() || n == "none" || n == "local") {
            return;
        }
        let client = X11rbClient::init(self.c.clone(), self.screen, None);
        self.method = client.ok().map(|client| Method { client, state: State::default() });
    }

    /// Handles what the server of the input method says.
    pub(super) fn method_event(&mut self, e: X) -> Option<X> {
        if self.method.is_none() {
            return Some(e);
        }
        if let X::ClientMessage(m) = &e
            && self.find(m.window).is_none()
        {
            let bytes = match m.format {
                32 => {
                    let [len, property, ..] = m.data.as_data32();
                    let get = self.c.get_property(false, m.window, property, AtomEnum::ANY, 0, len);
                    // Other messages have nothing there.
                    get.ok().and_then(|c| c.reply().ok()).map(|p| p.value).filter(|v| !v.is_empty())
                }
                8 => Some(m.data.as_data8().to_vec()),
                _ => None,
            };
            if bytes.is_some_and(|b| !is_readable(&b)) {
                return None;
            }
        }
        let m = self.method.as_mut()?;
        let known = m.client.filter_event(&e, &mut m.state);
        self.handle_said();
        match known {
            Ok(false) => Some(e),
            Ok(true) => None,
            Err(ClientError::XimError(..) | ClientError::InvalidReply) => None,
            Err(_) => {
                self.method = None;
                None
            }
        }
    }

    fn handle_said(&mut self) {
        let Some(m) = &mut self.method else { return };
        for said in std::mem::take(&mut m.state.out) {
            let Some(id) = self.focus else { return };
            match said {
                Said::Key(e) => self.key(&e),
                Said::Text(t) => self.out.push(Event::Committed(id, t)),
                Said::Composed(t, at) => self.out.push(Event::Composed(id, t, at..at)),
            }
        }
    }

    /// Lets the input method see a key first. Returns whether it does.
    pub(super) fn forward(&mut self, e: &KeyPressEvent) -> bool {
        let Some(m) = &mut self.method else { return false };
        let Some(ic) = m.state.ic else { return false };
        let sent = m.client.forward_event(m.state.im, ic, ForwardEventFlag::empty(), e);
        if sent.is_err() {
            self.method = None;
        }
        self.method.is_some()
    }

    /// The server is gone, so that keys sent to it would be lost.
    pub(super) fn method_error(&mut self, e: &X11Error) {
        const SEND_EVENT: u8 = 25;
        let to_nobody = e.error_kind == x11rb::protocol::ErrorKind::Window && e.major_opcode == SEND_EVENT;
        if to_nobody && self.method.is_some() && self.windows.iter().all(|w| w.x != e.bad_value) {
            self.method = None;
            self.asked_method = false;
        }
    }

    pub(super) fn focus_method(&mut self, window: Option<Window>) {
        let Some(m) = &mut self.method else { return };
        let window = window.unwrap_or(0);
        if window == m.state.window {
            return;
        }
        m.state.window = window;
        if window == 0 {
            m.state.asked_for = 0;
            if let Some(ic) = m.state.ic.take() {
                let _ = m.client.destroy_ic(m.state.im, ic);
            }
            m.state.compose(vec![], 0);
            self.handle_said();
        } else {
            let _ = m.state.create(&mut m.client);
        }
    }

    pub(super) fn leave_method(&mut self, window: Window) {
        if self.method.as_ref().is_some_and(|m| m.state.window == window) {
            self.focus_method(None);
        }
    }

    pub(super) fn place_method(&mut self, id: WindowId, caret: Option<Rect>) {
        if !self.asked_method && caret.is_some() {
            self.start_method();
        }
        if self.method.is_none() {
            return;
        }
        let Some(w) = self.window(id) else { return };
        let (x, margin, scale) = (w.x, w.placement.margin(), w.placement.scale);
        let Some(r) = caret else { return self.focus_method(None) };
        let at = |v: f32| (v * scale).round() as i16;
        let caret = (at(margin[0] + r.x), at(margin[1] + r.y + r.h));
        self.focus_method(Some(x));
        let Some(m) = &mut self.method else { return };
        if m.state.caret != caret {
            m.state.caret = caret;
            let Some(ic) = m.state.ic else { return };
            let caret = xim::Point { x: caret.0, y: caret.1 };
            let build = m.client.build_ic_attributes();
            let place = build.nested_list(AttributeName::PreeditAttributes, |b| {
                b.push(AttributeName::SpotLocation, caret);
            });
            let place = place.build();
            let _ = m.client.set_ic_values(m.state.im, ic, place);
        }
    }

    /// Drops unfinished text with a new context.
    pub(super) fn restart_method(&mut self, _id: WindowId) {
        let Some(m) = &mut self.method else { return };
        if !m.state.composed.is_empty() {
            m.state.composed.clear();
            m.state.asked_for = 0;
            let _ = m.state.create(&mut m.client);
        }
    }
}
