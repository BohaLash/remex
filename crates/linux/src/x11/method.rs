//! Input methods, with which people write Chinese, Japanese and many other
//! languages.

use super::X11;
use crate::display::Event;
use remex_editor::WindowId;
use remex_ui::Rect;
use std::rc::Rc;
use std::time::{Duration, Instant};
use x11rb::protocol::Event as X;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::X11Error;
use xim::x11rb::X11rbClient;
use xim::{
    AHashMap, AttributeName, Client, ClientCore, ClientError, ClientHandler, CommitData, Feedback,
    ForwardEventFlag, InputStyle, PreeditDrawStatus, Request,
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
    /// One for each window, as long as that is there: servers remember in them
    /// whether the user switched the input method on.
    contexts: AHashMap<Window, u16>,
    /// The window for which a context was asked for.
    asking: Option<Window>,
    ready: bool,
    /// The one that has the keys and a caret, or zero.
    window: Window,
    caret: (i16, i16),
    composed: Vec<char>,
    /// When unfinished text was dropped. What comes until the server knows is
    /// old.
    reset: Option<Instant>,
    out: Vec<Said>,
}

enum Said {
    Key(KeyPressEvent),
    Text(String),
    Composed(String, usize),
}

impl State {
    /// The context that gets the keys.
    fn context(&self) -> Option<u16> {
        self.contexts.get(&self.window).copied()
    }

    /// Asks for a context of the window if it has none.
    fn create(&mut self, client: &mut Server) -> Done {
        if !self.ready || self.window == 0 || self.asking.is_some() || self.context().is_some() {
            return Ok(());
        }
        self.asking = Some(self.window);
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

    /// Moves the keys to another window, or to none.
    fn focus(&mut self, client: &mut Server, window: Window) -> Done {
        if let Some(ic) = self.context() {
            self.drop_text(client)?;
            client.unset_focus(self.im, ic)?;
        }
        self.window = window;
        // It is told again.
        self.caret = (i16::MIN, i16::MIN);
        match self.context() {
            Some(ic) => client.set_focus(self.im, ic),
            None => self.create(client),
        }
    }

    /// Ends unfinished text without taking it.
    fn drop_text(&mut self, client: &mut Server) -> Done {
        let (true, Some(ic)) = (!self.composed.is_empty(), self.context()) else { return Ok(()) };
        self.composed.clear();
        self.reset = Some(Instant::now());
        client.send_req(Request::ResetIc { input_method_id: self.im, input_context_id: ic })
    }

    /// Is what comes for this context still wanted?
    fn is_wanted(&self, ic: u16) -> bool {
        const LONGEST: Duration = Duration::from_millis(500);
        self.context() == Some(ic) && self.reset.is_none_or(|t| t.elapsed() > LONGEST)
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
        match self.asking.take() {
            // That one is closed already.
            None | Some(0) => client.destroy_ic(im, ic)?,
            Some(w) => {
                self.contexts.insert(w, ic);
                if w == self.window {
                    return client.set_focus(im, ic);
                }
            }
        }
        self.create(client)
    }

    fn handle_commit(&mut self, _: &mut Server, _: u16, ic: u16, text: &str) -> Done {
        if !self.is_wanted(ic) {
            return Ok(());
        }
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
        ic: u16,
        caret: i32,
        first: i32,
        len: i32,
        _: PreeditDrawStatus,
        text: &str,
        _: Vec<Feedback>,
    ) -> Done {
        if !self.is_wanted(ic) {
            return Ok(());
        }
        let mut all = self.composed.clone();
        let first = (first.max(0) as usize).min(all.len());
        let end = (first + len.max(0) as usize).min(all.len());
        all.splice(first..end, text.chars());
        self.compose(all, caret.max(0) as usize);
        Ok(())
    }

    fn handle_preedit_done(&mut self, _: &mut Server, _: u16, ic: u16) -> Done {
        if self.is_wanted(ic) {
            self.compose(vec![], 0);
        }
        Ok(())
    }
}

/// The message, if its text can be read. The library ends the program otherwise.
fn readable(bytes: &[u8]) -> Option<Request> {
    let good = |text: &[u8]| xim_ctext::compound_text_to_utf8(text).is_ok();
    let request = xim::read(bytes).ok()?;
    let is_good = match &request {
        Request::Commit { data: CommitData::Chars { commited, .. }, .. } => good(commited),
        Request::PreeditDraw { preedit_string, .. } => good(preedit_string),
        _ => true,
    };
    is_good.then_some(request)
}

impl X11 {
    fn start_method(&mut self) {
        self.asked_method = true;
        // Most people have none.
        let name = std::env::var("XMODIFIERS").unwrap_or_default();
        let name = name.strip_prefix("@im=").filter(|n| !matches!(*n, "" | "none" | "local"));
        let Some(name) = name else { return };
        if self.method_selection == 0
            && let Some(a) = self.c.intern_atom(false, format!("@server={name}").as_bytes()).ok()
            && let Ok(a) = a.reply()
        {
            // It may start later, or again.
            self.method_selection = a.atom;
            let change = SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE;
            drop(self.c.xfixes_select_selection_input(self.root, a.atom, change));
        }
        // The library would wait for an answer if there is none.
        let owner = self.c.get_selection_owner(self.method_selection).ok().and_then(|o| o.reply().ok());
        if owner.is_none_or(|o| o.owner == x11rb::NONE) {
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
            if let Some(b) = bytes {
                let request = readable(&b)?;
                if let (Request::ResetIcReply { .. }, Some(m)) = (request, &mut self.method) {
                    m.state.reset = None;
                }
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
                self.lose_method();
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
        let Some(ic) = m.state.context() else { return false };
        let sent = m.client.forward_event(m.state.im, ic, ForwardEventFlag::empty(), e);
        if sent.is_err() {
            self.lose_method();
        }
        self.method.is_some()
    }

    /// The server is gone, so that keys sent to it would be lost.
    pub(super) fn method_error(&mut self, e: &X11Error) {
        const SEND_EVENT: u8 = 25;
        let to_nobody = e.error_kind == x11rb::protocol::ErrorKind::Window && e.major_opcode == SEND_EVENT;
        if to_nobody && self.method.is_some() && self.windows.iter().all(|w| w.x != e.bad_value) {
            self.lose_method();
            self.asked_method = false;
        }
    }

    /// The input method ended, or another one took its place.
    pub(super) fn methods_changed(&mut self) {
        self.lose_method();
        self.asked_method = false;
    }

    /// Goes on without input method. What it had not finished is kept.
    fn lose_method(&mut self) {
        let Some(m) = self.method.take().filter(|m| !m.state.composed.is_empty()) else { return };
        if let Some(id) = self.focus {
            self.out.push(Event::Committed(id, m.state.composed.into_iter().collect()));
        }
    }

    pub(super) fn focus_method(&mut self, window: Option<Window>) {
        let Some(m) = &mut self.method else { return };
        let window = window.unwrap_or(0);
        if window != m.state.window {
            let _ = m.state.focus(&mut m.client, window);
        }
    }

    /// A window is closed.
    pub(super) fn leave_method(&mut self, window: Window) {
        let Some(m) = &mut self.method else { return };
        if m.state.window == window {
            let _ = m.state.focus(&mut m.client, 0);
        }
        if m.state.asking == Some(window) {
            m.state.asking = Some(0);
        }
        if let Some(ic) = m.state.contexts.remove(&window) {
            let _ = m.client.destroy_ic(m.state.im, ic);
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
            let Some(ic) = m.state.context() else { return };
            let caret = xim::Point { x: caret.0, y: caret.1 };
            let build = m.client.build_ic_attributes();
            let place = build.nested_list(AttributeName::PreeditAttributes, |b| {
                b.push(AttributeName::SpotLocation, caret);
            });
            let place = place.build();
            let _ = m.client.set_ic_values(m.state.im, ic, place);
        }
    }

    /// Drops unfinished text: the editor has it already.
    pub(super) fn restart_method(&mut self) {
        if let Some(m) = &mut self.method {
            let _ = m.state.drop_text(&mut m.client);
        }
    }
}
