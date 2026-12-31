//! Windows and input with Wayland.

use crate::display::{Board, Display, Dragged, Edge, Event, Placement, Point, Shape, WHEEL, Wanted, dropped};
use crate::keys::{Keyboard, Pressed};
use crate::memory::Memory;
use remex_editor::WindowId;
use remex_editor::keymap::mods;
use remex_raster::{Canvas, Frame, Raster, Shown};
use remex_ui::{Button, Rect, Scene};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::*;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape as Named, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
    zwp_primary_selection_device_v1::{self, ZwpPrimarySelectionDeviceV1},
    zwp_primary_selection_offer_v1::{self, ZwpPrimarySelectionOfferV1},
    zwp_primary_selection_source_v1::{self, ZwpPrimarySelectionSourceV1},
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    self, ChangeCause, ContentHint, ContentPurpose, ZwpTextInputV3,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{self, XdgActivationTokenV1};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1::ZxdgDecorationManagerV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::{
    self, Mode, ZxdgToplevelDecorationV1,
};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{
    self, ResizeEdge, State, WmCapabilities, XdgToplevel,
};
use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

/// The type of our own tabs, which no other application knows.
const TAB: &str = "application/x-remex-tab";
const FILES: &str = "text/uri-list";
const TEXTS: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"];

/// How long other applications may take to hand something over.
const PATIENCE: Duration = Duration::from_millis(1500);

struct Globals {
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    base: XdgWmBase,
    seat: Option<wl_seat::WlSeat>,
    decoration: Option<ZxdgDecorationManagerV1>,
    fractional: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    shapes: Option<WpCursorShapeManagerV1>,
    input: Option<ZwpTextInputManagerV3>,
    data: Option<wl_data_device_manager::WlDataDeviceManager>,
    primary: Option<ZwpPrimarySelectionDeviceManagerV1>,
    activation: Option<XdgActivationV1>,
    exporter: Option<ZxdgExporterV2>,
}

struct Buffer {
    id: u64,
    buffer: wl_buffer::WlBuffer,
    memory: Memory,
    size: (usize, usize),
    shown: Shown,
    busy: bool,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

struct Window {
    id: WindowId,
    surface: wl_surface::WlSurface,
    xdg: XdgSurface,
    top: XdgToplevel,
    decoration: Option<ZxdgToplevelDecorationV1>,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    outputs: Vec<wl_output::WlOutput>,
    /// The scale without parts, for old display servers.
    whole: i32,
    placement: Placement,
    /// The size to go back to from a maximized window.
    free: (f32, f32),
    /// The configuration that the next picture answers.
    serial: Option<u32>,
    placed: bool,
    /// The display server was told about these.
    told: Option<(Placement, Frame)>,
    buffers: Vec<Buffer>,
    presented: Shown,
    waiting: bool,
    exported: Option<(ZxdgExportedV2, String)>,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.buffers.clear();
        if let Some((e, _)) = &self.exported {
            e.destroy();
        }
        if let Some(d) = &self.decoration {
            d.destroy();
        }
        if let Some(f) = &self.fractional {
            f.destroy();
        }
        if let Some(v) = &self.viewport {
            v.destroy();
        }
        self.top.destroy();
        self.xdg.destroy();
        self.surface.destroy();
    }
}

impl Window {
    /// From a place on the surface to one in the contents.
    fn point(&self, (x, y): (f64, f64)) -> Point {
        let m = self.placement.margin();
        (x as f32 - m[0], y as f32 - m[1])
    }
}

#[derive(Default)]
struct Mouse {
    pointer: Option<wl_pointer::WlPointer>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    over: Option<WindowId>,
    at: (f64, f64),
    /// Of the last time that the mouse came in, for the cursor.
    entered: u32,
    /// Of the last press, for what is dragged.
    pressed: u32,
    scroll: (f32, f32),
    steps: (f32, f32),
    fingers: bool,
    stopped: bool,
}

/// A finger on the screen. It scrolls, or clicks if it does not move.
struct Finger {
    window: WindowId,
    id: i32,
    from: (f64, f64),
    at: (f64, f64),
    moved: bool,
    time: u32,
}

/// Something that another application offers.
struct Offer<T> {
    offer: T,
    types: Vec<String>,
}

#[derive(Default)]
struct Typing {
    input: Option<ZwpTextInputV3>,
    over: Option<WindowId>,
    caret: Option<Rect>,
    enabled: bool,
    /// What the input method said since the last time that it was done.
    composed: Option<(String, i32, i32)>,
    committed: Option<String>,
    delete: (u32, u32),
    is_composing: bool,
}

struct Drag {
    what: Dragged,
    source: wl_data_source::WlDataSource,
    surface: wl_surface::WlSurface,
    viewport: Option<WpViewport>,
    buffer: Option<Buffer>,
    over: Option<(WindowId, Point)>,
    /// It was let go above one of our windows.
    dropped: bool,
}

struct Inner {
    q: QueueHandle<Inner>,
    globals: Globals,
    windows: Vec<Window>,
    outputs: HashMap<wl_output::WlOutput, i32>,
    events: Vec<Event>,
    mouse: Mouse,
    finger: Option<Finger>,
    touch: Option<wl_touch::WlTouch>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    /// A layout that was not read yet, as that takes a while, with the
    /// modifiers.
    layout: Option<(Vec<u8>, [u32; 4])>,
    keys: Option<Keyboard>,
    focus: Option<WindowId>,
    /// How long a key is held until it repeats, and then between repeats.
    repeat: (Duration, Duration),
    repeating: Option<(u32, Instant)>,
    /// Of the last input, which allows things such as copying.
    serial: u32,
    shape: Shape,
    cursor: Option<(wayland_cursor::CursorTheme, u32, wl_surface::WlSurface)>,
    typing: Typing,
    device: Option<wl_data_device::WlDataDevice>,
    primary: Option<ZwpPrimarySelectionDeviceV1>,
    offers: Vec<Offer<wl_data_offer::WlDataOffer>>,
    primary_offers: Vec<Offer<ZwpPrimarySelectionOfferV1>>,
    copied: Option<wl_data_offer::WlDataOffer>,
    selected: Option<ZwpPrimarySelectionOfferV1>,
    own_copied: Option<(wl_data_source::WlDataSource, String)>,
    own_selected: Option<(ZwpPrimarySelectionSourceV1, String)>,
    /// What another application drags above a window.
    incoming: Option<(WindowId, wl_data_offer::WlDataOffer, Point, Option<String>)>,
    drag: Option<Drag>,
    token: Option<String>,
    bounds: (i32, i32),
    last_buffer: u64,
}

pub struct Wayland {
    connection: Connection,
    queue: EventQueue<Inner>,
    inner: Inner,
    gone: bool,
}

impl Wayland {
    /// Connects to the display server, if it is one for Wayland.
    pub fn new() -> Option<Wayland> {
        let connection = Connection::connect_to_env().ok()?;
        let (list, mut queue) = registry_queue_init::<Inner>(&connection).ok()?;
        let q = queue.handle();
        let globals = Globals {
            compositor: list.bind(&q, 4..=6, ()).ok()?,
            shm: list.bind(&q, 1..=1, ()).ok()?,
            base: list.bind(&q, 1..=5, ()).ok()?,
            seat: list.bind(&q, 1..=8, ()).ok(),
            decoration: list.bind(&q, 1..=1, ()).ok(),
            fractional: list.bind(&q, 1..=1, ()).ok(),
            viewporter: list.bind(&q, 1..=1, ()).ok(),
            shapes: list.bind(&q, 1..=1, ()).ok(),
            input: list.bind(&q, 1..=1, ()).ok(),
            data: list.bind(&q, 3..=3, ()).ok(),
            primary: list.bind(&q, 1..=1, ()).ok(),
            activation: list.bind(&q, 1..=1, ()).ok(),
            exporter: list.bind(&q, 1..=1, ()).ok(),
        };
        let mut inner = Inner {
            outputs: bind_outputs(&list, &q),
            q,
            globals,
            windows: vec![],
            events: vec![],
            mouse: Mouse::default(),
            finger: None,
            touch: None,
            keyboard: None,
            layout: None,
            keys: None,
            focus: None,
            repeat: (Duration::from_millis(400), Duration::from_millis(33)),
            repeating: None,
            serial: 0,
            shape: Shape::Arrow,
            cursor: None,
            typing: Typing::default(),
            device: None,
            primary: None,
            offers: vec![],
            primary_offers: vec![],
            copied: None,
            selected: None,
            own_copied: None,
            own_selected: None,
            incoming: None,
            drag: None,
            token: None,
            bounds: (0, 0),
            last_buffer: 0,
        };
        inner.get_devices();
        // Learns what the seat has and how the outputs are scaled.
        queue.roundtrip(&mut inner).ok()?;
        Some(Wayland { connection, queue, inner, gone: false })
    }

    /// Waits for an answer, but not forever.
    fn wait_for(&mut self, done: impl Fn(&Inner) -> bool) -> bool {
        let end = Instant::now() + PATIENCE;
        while !done(&self.inner) {
            if self.queue.flush().is_err() || self.queue.dispatch_pending(&mut self.inner).is_err() {
                return false;
            }
            if done(&self.inner) {
                break;
            }
            let Some(guard) = self.queue.prepare_read() else { continue };
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || !crate::wait_for(self.connection.as_fd().as_raw_fd(), left) {
                return false;
            }
            let _ = guard.read();
        }
        true
    }
}

fn bind_outputs(list: &GlobalList, q: &QueueHandle<Inner>) -> HashMap<wl_output::WlOutput, i32> {
    let bind =
        |g: &wayland_client::globals::Global| (list.registry().bind(g.name, g.version.min(4), q, ()), 1);
    let all = list.contents();
    all.with_list(|l| l.iter().filter(|g| g.interface == "wl_output").map(bind).collect())
}

/// Reads all that is written to a pipe, unless nothing comes for too long.
fn read_all(fd: OwnedFd) -> Option<Vec<u8>> {
    let last = Instant::now() + PATIENCE * 6;
    let mut end = Instant::now() + PATIENCE;
    let mut file = std::fs::File::from(fd);
    let (mut out, mut part) = (vec![], [0; 16384]);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() || !crate::wait_for(file.as_raw_fd(), left) {
            return None;
        }
        match file.read(&mut part) {
            Ok(0) => return Some(out),
            Ok(n) => {
                out.extend_from_slice(&part[..n]);
                end = (Instant::now() + PATIENCE).min(last);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // Safety: both are open if this succeeds.
    unsafe {
        let ok = libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) == 0;
        ok.then(|| (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

/// Hands text over. Who asked for it may read slowly, and may even be this
/// thread.
fn send(fd: OwnedFd, text: String) {
    std::thread::spawn(move || drop(std::fs::File::from(fd).write_all(text.as_bytes())));
}

fn best_text(types: &[String]) -> Option<&str> {
    TEXTS.into_iter().find_map(|t| types.iter().find(|o| o.eq_ignore_ascii_case(t))).map(String::as_str)
}

impl Inner {
    fn window(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn window_of(&self, s: &wl_surface::WlSurface) -> Option<&Window> {
        self.windows.iter().find(|w| w.surface == *s)
    }

    fn get_devices(&mut self) {
        let Some(seat) = &self.globals.seat else { return };
        self.device = self.globals.data.as_ref().map(|d| d.get_data_device(seat, &self.q, ()));
        self.primary = self.globals.primary.as_ref().map(|p| p.get_device(seat, &self.q, ()));
        self.typing.input = self.globals.input.as_ref().map(|i| i.get_text_input(seat, &self.q, ()));
    }

    fn load_keys(&mut self) {
        let Some((text, m)) = self.layout.take() else { return };
        self.keys = self.keys.take().or_else(Keyboard::new);
        if let Some(k) = &mut self.keys {
            k.load_text(&text);
            k.set_modifiers(m[0], m[1], m[2], m[3]);
        }
    }

    fn held(&mut self) -> u8 {
        if self.layout.as_ref().is_some_and(|l| l.1[0] | l.1[1] != 0) {
            self.load_keys();
        }
        self.keys.as_ref().map_or(0, Keyboard::held)
    }

    /// Memory for a picture of some size.
    fn new_buffer(&mut self, (w, h): (usize, usize), owner: WindowId) -> Option<Buffer> {
        let memory = Memory::new(w * h)?;
        self.last_buffer += 1;
        let pool = self.globals.shm.create_pool(memory.fd(), (memory.len() * 4) as i32, &self.q, ());
        let format = wl_shm::Format::Argb8888;
        let id = (owner, self.last_buffer);
        let buffer = pool.create_buffer(0, w as i32, h as i32, (w * 4) as i32, format, &self.q, id);
        pool.destroy();
        let size = (w, h);
        Some(Buffer { id: self.last_buffer, buffer, memory, size, shown: Shown::default(), busy: false })
    }

    fn emit_place(&mut self, id: WindowId) {
        let Some(w) = self.window(id) else { return };
        w.placed = true;
        let p = w.placement;
        self.events.push(Event::Placed(id, p));
    }

    /// Finds the scale that a window needs, for servers without fractions.
    fn update_scale(&mut self, id: WindowId) {
        let outputs = &self.outputs;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id && w.fractional.is_none()) else { return };
        let of_outputs = w.outputs.iter().filter_map(|o| outputs.get(o)).max().copied();
        let scale = if w.whole > 0 { w.whole } else { of_outputs.unwrap_or(1) } as f32;
        if w.placement.scale != scale {
            w.placement.scale = scale;
            if w.placed {
                self.emit_place(id);
            }
        }
    }

    fn apply_cursor(&mut self) {
        let Some(pointer) = &self.mouse.pointer else { return };
        if self.mouse.over.is_none() {
            return;
        }
        let serial = self.mouse.entered;
        if self.shape == Shape::None {
            return pointer.set_cursor(serial, None, 0, 0);
        }
        if let Some(d) = &self.mouse.shape_device {
            return d.set_shape(serial, named(self.shape));
        }
        let scale = self.outputs.values().max().copied().unwrap_or(1).max(1);
        let size =
            std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24) * scale as u32;
        if self.cursor.as_ref().is_none_or(|c| c.1 != size) {
            let connection = Connection::from_backend(self.backend());
            let Ok(theme) = wayland_cursor::CursorTheme::load(&connection, self.globals.shm.clone(), size)
            else {
                return;
            };
            let surface = self.globals.compositor.create_surface(&self.q, ());
            self.cursor = Some((theme, size, surface));
        }
        let Some((theme, _, surface)) = &mut self.cursor else { return };
        for name in self.shape.names() {
            let Some(cursor) = theme.get_cursor(name) else { continue };
            let image = &cursor[0];
            let (hot, size) = (image.hotspot(), image.dimensions());
            surface.set_buffer_scale(scale);
            surface.attach(Some(image), 0, 0);
            surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
            surface.commit();
            return pointer.set_cursor(serial, Some(surface), hot.0 as i32 / scale, hot.1 as i32 / scale);
        }
    }

    fn backend(&self) -> wayland_client::backend::Backend {
        let weak = self.globals.compositor.backend();
        weak.upgrade().expect("the connection is open while this runs")
    }

    fn forget_partial(&mut self) {
        if let Some(k) = &mut self.keys {
            k.forget_partial();
        }
    }

    fn mouse_moved(&mut self) {
        let held = self.held();
        let Some(id) = self.mouse.over else { return };
        let at = self.mouse.at;
        if let Some(p) = self.window(id).map(|w| w.point(at)) {
            self.events.push(Event::Moved(id, p, held));
        }
    }

    fn mouse_place(&mut self) -> Option<(WindowId, Point)> {
        let (id, at) = (self.mouse.over?, self.mouse.at);
        Some((id, self.window(id)?.point(at)))
    }

    /// All parts of an event of the mouse are there.
    fn mouse_done(&mut self) {
        let (steps, scroll) = (std::mem::take(&mut self.mouse.steps), std::mem::take(&mut self.mouse.scroll));
        let stopped = std::mem::take(&mut self.mouse.stopped);
        let held = self.held();
        let Some((id, at)) = self.mouse_place() else { return };
        let by = match steps {
            (0.0, 0.0) => scroll,
            _ => (steps.0 * WHEEL, steps.1 * WHEEL),
        };
        if by != (0.0, 0.0) {
            // Shift turns the wheel to the side.
            let side = held & mods::SHIFT != 0 && by.0 == 0.0 && steps != (0.0, 0.0);
            let by = if side { (by.1, 0.0) } else { by };
            self.events.push(Event::Scrolled(id, at, (-by.0, -by.1), held));
        } else if stopped && self.mouse.fingers {
            self.events.push(Event::Scrolled(id, at, (0.0, 0.0), held));
        }
    }

    fn key_down(&mut self, code: u32) {
        let (Some(id), Some(keys)) = (self.focus, &mut self.keys) else { return };
        if let Pressed::Key(p) = keys.press(code) {
            self.events.push(Event::Key(id, p));
        }
    }

    /// Repeats the key that is held.
    fn repeat_keys(&mut self) {
        let now = Instant::now();
        // After a long pause there are no old repeats to catch up with.
        if let Some((code, due)) = self.repeating.filter(|r| r.1 <= now) {
            self.repeating = Some((code, (due + self.repeat.1).max(now)));
            self.key_down(code);
        }
    }

    fn set_typing(&mut self) {
        let t = &mut self.typing;
        let (Some(input), Some(_)) = (&t.input, t.over) else { return };
        let Some(r) = t.caret else {
            if std::mem::take(&mut t.enabled) {
                input.disable();
                input.commit();
            }
            return;
        };
        if !std::mem::replace(&mut t.enabled, true) {
            input.enable();
            input.set_content_type(ContentHint::None, ContentPurpose::Normal);
            input.set_text_change_cause(ChangeCause::Other);
        }
        input.set_cursor_rectangle(r.x as i32, r.y as i32, r.w.ceil() as i32, r.h.ceil() as i32);
        input.commit();
    }

    fn type_of(&self, offer: &wl_data_offer::WlDataOffer) -> Option<String> {
        let types = &self.offers.iter().find(|o| o.offer == *offer)?.types;
        let has = |t: &str| types.iter().any(|x| x == t);
        [TAB, FILES].into_iter().find(|t| has(t)).or_else(|| best_text(types)).map(str::to_owned)
    }

    /// Reads what is offered in one of its types.
    fn receive(&self, get: impl FnOnce(std::os::fd::BorrowedFd)) -> Option<Vec<u8>> {
        let (from, to) = pipe()?;
        get(to.as_fd());
        drop(to);
        self.backend().flush().ok()?;
        read_all(from)
    }

    /// Forgets offers that are not in use.
    fn drop_offers(&mut self) {
        let used = [self.copied.as_ref(), self.incoming.as_ref().map(|i| &i.1)];
        self.offers.retain(|o| {
            let keep = used.contains(&Some(&o.offer));
            if !keep {
                o.offer.destroy();
            }
            keep
        });
    }

    fn end_drag(&mut self, screen: bool) {
        if let Some(d) = self.drag.take() {
            d.source.destroy();
            if let Some(v) = &d.viewport {
                v.destroy();
            }
            d.surface.destroy();
            if d.what == Dragged::Tab {
                self.events.push(Event::DragEnded(d.over.filter(|_| !screen), None));
            } else {
                self.events.push(Event::DragEnded(None, None));
            }
        }
    }
}

fn named(s: Shape) -> Named {
    match s {
        Shape::Arrow | Shape::None => Named::Default,
        Shape::Text => Named::Text,
        Shape::Hand => Named::Pointer,
        Shape::ResizeH => Named::ColResize,
        Shape::ResizeV => Named::RowResize,
        Shape::Grab => Named::Grabbing,
        Shape::Edge(Edge::Top) => Named::NResize,
        Shape::Edge(Edge::Bottom) => Named::SResize,
        Shape::Edge(Edge::Left) => Named::WResize,
        Shape::Edge(Edge::Right) => Named::EResize,
        Shape::Edge(Edge::TopLeft) => Named::NwResize,
        Shape::Edge(Edge::TopRight) => Named::NeResize,
        Shape::Edge(Edge::BottomLeft) => Named::SwResize,
        Shape::Edge(Edge::BottomRight) => Named::SeResize,
    }
}

impl Display for Wayland {
    fn fd(&self) -> RawFd {
        self.connection.as_fd().as_raw_fd()
    }

    fn due(&mut self) -> Option<Instant> {
        // Answers that were waited for may have brought events with them.
        let _ = self.queue.dispatch_pending(&mut self.inner);
        if !self.inner.events.is_empty() {
            return Some(Instant::now());
        }
        self.inner.repeating.map(|r| r.1)
    }

    fn events(&mut self) -> Vec<Event> {
        let mut ok = self.queue.dispatch_pending(&mut self.inner).is_ok();
        if let Some(guard) = self.queue.prepare_read() {
            ok &= match guard.read() {
                Ok(_) => true,
                Err(wayland_client::backend::WaylandError::Io(e)) => {
                    e.kind() == std::io::ErrorKind::WouldBlock
                }
                Err(_) => false,
            };
        }
        ok &= self.queue.dispatch_pending(&mut self.inner).is_ok();
        self.inner.repeat_keys();
        if !ok && !std::mem::replace(&mut self.gone, true) {
            if let Some(e) = self.connection.protocol_error() {
                eprintln!("remex: {e}");
            }
            self.inner.events.push(Event::Gone);
        }
        std::mem::take(&mut self.inner.events)
    }

    fn flush(&mut self) {
        let _ = self.connection.flush();
    }

    fn open(&mut self, id: WindowId, wanted: &Wanted) {
        let i = &mut self.inner;
        let surface = i.globals.compositor.create_surface(&i.q, ());
        let xdg = i.globals.base.get_xdg_surface(&surface, &i.q, id);
        let top = xdg.get_toplevel(&i.q, id);
        top.set_app_id(crate::APP_ID.to_owned());
        top.set_title("Remex".to_owned());
        top.set_min_size(320, 200);
        if wanted.maximized {
            top.set_maximized();
        }
        if wanted.full_screen {
            top.set_fullscreen(None);
        }
        let decoration = i.globals.decoration.as_ref().map(|d| d.get_toplevel_decoration(&top, &i.q, id));
        if let Some(d) = &decoration {
            d.set_mode(if wanted.system_bar { Mode::ServerSide } else { Mode::ClientSide });
        }
        let viewport = i.globals.viewporter.as_ref().map(|v| v.get_viewport(&surface, &i.q, ()));
        let fractional = viewport.as_ref().and(i.globals.fractional.as_ref());
        let fractional = fractional.map(|f| f.get_fractional_scale(&surface, &i.q, id));
        surface.commit();
        // Most people have one screen, or several of the same kind.
        let scale = i.outputs.values().max().copied().unwrap_or(1).max(1) as f32;
        let placement = Placement { size: wanted.size, scale, shadow: true, ..Placement::default() };
        i.windows.push(Window {
            id,
            surface,
            xdg,
            top,
            decoration,
            viewport,
            fractional,
            outputs: vec![],
            whole: 0,
            placement,
            free: wanted.size,
            serial: None,
            placed: false,
            told: None,
            buffers: vec![],
            presented: Shown::default(),
            waiting: false,
            exported: None,
        });
        self.flush();
    }

    fn close(&mut self, id: WindowId) {
        let i = &mut self.inner;
        i.windows.retain(|w| w.id != id);
        i.mouse.over.take_if(|w| *w == id);
        i.typing.over.take_if(|w| *w == id);
        i.finger.take_if(|f| f.window == id);
        i.incoming.take_if(|x| x.0 == id);
        if i.focus.take_if(|w| *w == id).is_some() {
            i.repeating = None;
        }
        self.flush();
    }

    fn present(&mut self, id: WindowId, raster: &mut Raster, scene: &Scene, focused: bool) -> bool {
        let i = &mut self.inner;
        let Some(n) = i.windows.iter().position(|w| w.id == id && w.placed) else { return false };
        let w = &i.windows[n];
        let (p, px) = (w.placement, w.placement.pixels());
        let frame = p.frame(focused);
        let areas = raster.plan(scene, px, frame, &w.presented);
        let changed = w.told != Some((p, frame));
        if areas.is_empty() && !changed && w.serial.is_none() {
            return false;
        }
        let size = frame.size(px);
        let w = &mut i.windows[n];
        if !areas.is_empty() {
            w.buffers.retain(|b| b.busy || b.size == size);
            if !w.buffers.iter().any(|b| !b.busy) {
                let Some(new) = i.new_buffer(size, id) else { return false };
                i.windows[n].buffers.push(new);
            }
        }
        let w = &mut i.windows[n];
        if let Some(serial) = w.serial.take() {
            w.xdg.ack_configure(serial);
        }
        if changed {
            tell(&i.globals, &i.q, w, &p, frame);
        }
        // The one that needs the fewest changes is the last one.
        if !areas.is_empty()
            && let Some(b) = w.buffers.iter_mut().filter(|b| !b.busy).max_by_key(|b| b.shown == w.presented)
        {
            raster.draw(scene, Canvas { pixels: b.memory.pixels(), stride: size.0 }, &mut b.shown);
            w.surface.attach(Some(&b.buffer), 0, 0);
            for [x, y, w_, h] in areas {
                w.surface.damage_buffer(x as i32, y as i32, w_ as i32, h as i32);
            }
            b.busy = true;
            raster.planned(&mut w.presented);
        }
        w.surface.frame(&i.q, id);
        w.waiting = true;
        w.surface.commit();
        self.flush();
        true
    }

    fn rest(&mut self) {
        for w in &mut self.inner.windows {
            // The one on the screen stays, though it may be free already.
            let shown = w.presented.clone();
            let last = w.buffers.iter().rposition(|b| b.shown == shown).map(|i| w.buffers[i].id);
            w.buffers.retain(|b| b.busy || Some(b.id) == last);
        }
    }

    fn set_title(&mut self, id: WindowId, title: &str) {
        if let Some(w) = self.inner.window(id) {
            // Longer messages would end the connection.
            w.top.set_title(title.chars().take(500).collect());
        }
    }

    fn set_cursor(&mut self, shape: Shape) {
        if self.inner.shape != shape {
            self.inner.shape = shape;
            self.inner.apply_cursor();
        }
    }

    fn start_move(&mut self, id: WindowId) {
        let i = &self.inner;
        if let (Some(w), Some(seat)) = (i.windows.iter().find(|w| w.id == id), &i.globals.seat) {
            w.top._move(seat, i.mouse.pressed);
        }
    }

    fn start_resize(&mut self, id: WindowId, edge: Edge) {
        let i = &self.inner;
        if let (Some(w), Some(seat)) = (i.windows.iter().find(|w| w.id == id), &i.globals.seat) {
            let edge = match edge {
                Edge::Top => ResizeEdge::Top,
                Edge::Bottom => ResizeEdge::Bottom,
                Edge::Left => ResizeEdge::Left,
                Edge::Right => ResizeEdge::Right,
                Edge::TopLeft => ResizeEdge::TopLeft,
                Edge::TopRight => ResizeEdge::TopRight,
                Edge::BottomLeft => ResizeEdge::BottomLeft,
                Edge::BottomRight => ResizeEdge::BottomRight,
            };
            w.top.resize(seat, i.mouse.pressed, edge);
        }
    }

    fn show_window_menu(&mut self, id: WindowId, at: Point) {
        let i = &self.inner;
        if let (Some(w), Some(seat)) = (i.windows.iter().find(|w| w.id == id), &i.globals.seat) {
            // Counted from the corner of the contents.
            w.top.show_window_menu(seat, i.mouse.pressed, at.0 as i32, at.1 as i32);
        }
    }

    fn minimize(&mut self, id: WindowId) {
        if let Some(w) = self.inner.window(id) {
            w.top.set_minimized();
        }
    }

    fn set_maximized(&mut self, id: WindowId, on: bool) {
        if let Some(w) = self.inner.window(id) {
            if on { w.top.set_maximized() } else { w.top.unset_maximized() }
        }
    }

    fn set_full_screen(&mut self, id: WindowId, on: bool) {
        if let Some(w) = self.inner.window(id) {
            if on { w.top.set_fullscreen(None) } else { w.top.unset_fullscreen() }
        }
    }

    fn activate(&mut self, id: WindowId, token: Option<&str>) {
        let own = if token.is_none() { self.activation_token(id) } else { None };
        let i = &self.inner;
        let w = i.windows.iter().find(|w| w.id == id);
        if let (Some(a), Some(t), Some(w)) = (&i.globals.activation, token.map(str::to_owned).or(own), w) {
            a.activate(t, &w.surface);
        }
    }

    fn activation_token(&mut self, id: WindowId) -> Option<String> {
        let i = &mut self.inner;
        let t = i.globals.activation.as_ref()?.get_activation_token(&i.q, ());
        if let Some(seat) = &i.globals.seat {
            t.set_serial(i.serial, seat);
        }
        if let Some(w) = i.windows.iter().find(|w| Some(w.id) == i.focus.or(Some(id))) {
            t.set_surface(&w.surface);
        }
        t.commit();
        i.token = None;
        self.wait_for(|i| i.token.is_some());
        t.destroy();
        self.inner.token.take()
    }

    fn handle(&mut self, id: WindowId) -> String {
        let i = &mut self.inner;
        if let (Some(e), Some(w)) = (&i.globals.exporter, i.windows.iter_mut().find(|w| w.id == id))
            && w.exported.is_none()
        {
            w.exported = Some((e.export_toplevel(&w.surface, &i.q, id), String::new()));
        }
        let of = |i: &Inner| {
            let w = i.windows.iter().find(|w| w.id == id);
            w.and_then(|w| w.exported.as_ref()).map(|e| e.1.clone())
        };
        if of(&self.inner).is_some() {
            self.wait_for(|i| of(i).is_some_and(|h| !h.is_empty()));
        }
        of(&self.inner).filter(|h| !h.is_empty()).map_or(String::new(), |h| format!("wayland:{h}"))
    }

    fn text(&mut self, board: Board) -> Option<String> {
        let i = &self.inner;
        let own = match board {
            Board::Clipboard => i.own_copied.as_ref().map(|o| &o.1),
            Board::Selection => i.own_selected.as_ref().map(|o| &o.1),
        };
        if let Some(text) = own {
            return Some(text.clone());
        }
        let bytes = match board {
            Board::Clipboard => {
                let offer = i.copied.as_ref()?;
                let kind = best_text(&i.offers.iter().find(|o| o.offer == *offer)?.types)?;
                i.receive(|fd| offer.receive(kind.to_owned(), fd))
            }
            Board::Selection => {
                let offer = i.selected.as_ref()?;
                let kind = best_text(&i.primary_offers.iter().find(|o| o.offer == *offer)?.types)?;
                i.receive(|fd| offer.receive(kind.to_owned(), fd))
            }
        }?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn set_text(&mut self, board: Board, text: &str) {
        let i = &mut self.inner;
        match (board, &i.globals.data, &i.globals.primary) {
            (Board::Clipboard, Some(manager), _) => {
                let source = manager.create_data_source(&i.q, ());
                TEXTS.iter().for_each(|t| source.offer((*t).to_owned()));
                if let Some(d) = &i.device {
                    d.set_selection(Some(&source), i.serial);
                }
                if let Some((old, _)) = i.own_copied.replace((source, text.to_owned())) {
                    old.destroy();
                }
            }
            (Board::Selection, _, Some(manager)) => {
                let source = manager.create_source(&i.q, ());
                TEXTS.iter().for_each(|t| source.offer((*t).to_owned()));
                if let Some(d) = &i.primary {
                    d.set_selection(Some(&source), i.serial);
                }
                if let Some((old, _)) = i.own_selected.replace((source, text.to_owned())) {
                    old.destroy();
                }
            }
            _ => {}
        }
    }

    fn start_drag(&mut self, id: WindowId, what: Dragged, raster: &mut Raster, icon: &Scene, size: Point) {
        let i = &mut self.inner;
        let (Some(manager), Some(device)) = (&i.globals.data, &i.device) else { return };
        let Some(w) = i.windows.iter().find(|w| w.id == id) else { return };
        let source = manager.create_data_source(&i.q, ());
        match &what {
            Dragged::Tab => {
                source.offer(TAB.to_owned());
                source.set_actions(DndAction::Move);
            }
            Dragged::File(_) => {
                source.offer(FILES.to_owned());
                TEXTS.iter().for_each(|t| source.offer((*t).to_owned()));
                source.set_actions(DndAction::Copy | DndAction::Move);
            }
        }
        let surface = i.globals.compositor.create_surface(&i.q, ());
        device.start_drag(Some(&source), &w.surface, Some(&surface), i.mouse.pressed);
        let scale = w.placement.scale;
        let viewport = i.globals.viewporter.as_ref().filter(|_| scale.fract() != 0.0);
        let viewport = viewport.map(|v| v.get_viewport(&surface, &i.q, ()));
        let (pw, ph) = ((size.0 * scale).round() as usize, (size.1 * scale).round() as usize);
        let mut buffer = i.new_buffer((pw, ph), id);
        if let Some(b) = &mut buffer {
            raster.plan(icon, (pw, ph), Frame::default(), &b.shown);
            raster.draw(icon, Canvas { pixels: b.memory.pixels(), stride: pw }, &mut b.shown);
            match &viewport {
                Some(v) => v.set_destination(size.0.round() as i32, size.1.round() as i32),
                None => surface.set_buffer_scale(scale as i32),
            }
            if surface.version() >= 5 {
                surface.attach(Some(&b.buffer), 0, 0);
                surface.offset(8, 8);
            } else {
                surface.attach(Some(&b.buffer), 8, 8);
            }
            surface.damage_buffer(0, 0, pw as i32, ph as i32);
            surface.commit();
        }
        i.drag = Some(Drag { what, source, surface, viewport, buffer, over: None, dropped: false });
        self.flush();
    }

    fn show_dragged(&mut self, on: bool) {
        if let Some(d) = &self.inner.drag {
            d.surface.attach(d.buffer.as_ref().filter(|_| on).map(|b| &b.buffer), 0, 0);
            d.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            d.surface.commit();
            self.flush();
        }
    }

    fn cancel_drag(&mut self) {
        self.inner.end_drag(true);
        self.inner.events.retain(|e| !matches!(e, Event::DragEnded(..)));
        self.flush();
    }

    fn set_caret(&mut self, id: WindowId, caret: Option<Rect>) {
        let i = &mut self.inner;
        if i.typing.over != Some(id) {
            return;
        }
        let margin = i.window(id).map_or([0.0; 4], |w| w.placement.margin());
        let caret = caret.map(|r| Rect { x: r.x + margin[0], y: r.y + margin[1], ..r });
        if i.typing.caret != caret || i.typing.enabled != caret.is_some() {
            i.typing.caret = caret;
            i.set_typing();
        }
    }

    fn reset_input(&mut self, _id: WindowId) {
        let i = &mut self.inner;
        if std::mem::take(&mut i.typing.is_composing) {
            // The input method starts anew.
            let caret = i.typing.caret.take();
            i.set_typing();
            i.typing.caret = caret;
            i.set_typing();
        }
    }
}

/// Tells the display server how large a window is and which parts of it are
/// opaque.
fn tell(g: &Globals, q: &QueueHandle<Inner>, w: &mut Window, p: &Placement, frame: Frame) {
    let (m, (width, height)) = (p.margin().map(|m| m as i32), (p.size.0 as i32, p.size.1 as i32));
    w.xdg.set_window_geometry(m[0], m[1], width, height);
    match &w.viewport {
        Some(v) => {
            w.surface.set_buffer_scale(1);
            v.set_destination(width + m[0] + m[2], height + m[1] + m[3]);
        }
        None => w.surface.set_buffer_scale(p.scale as i32),
    }
    let region = || g.compositor.create_region(q, ());
    let radius = (frame.radius as f32 / p.scale).ceil() as i32;
    let opaque = region();
    opaque.add(m[0] + radius, m[1], width - 2 * radius, height);
    opaque.add(m[0], m[1] + radius, width, height - 2 * radius);
    w.surface.set_opaque_region(Some(&opaque));
    opaque.destroy();
    // Around the contents the edges can still be grabbed.
    let input = region();
    let grab = m.map(|m| m.min(GRAB));
    input.add(m[0] - grab[0], m[1] - grab[1], width + grab[0] + grab[2], height + grab[1] + grab[3]);
    w.surface.set_input_region(Some(&input));
    input.destroy();
    w.told = Some((*p, frame));
}

/// How far outside of a window its edges can be grabbed.
const GRAB: i32 = 10;

// Events

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Inner {
    fn event(
        i: &mut Self,
        registry: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, version } = e
            && interface == "wl_output"
        {
            i.outputs.insert(registry.bind(name, version.min(4), q, ()), 1);
        }
    }
}

delegate_noop!(Inner: ignore wl_compositor::WlCompositor);
delegate_noop!(Inner: ignore wl_shm::WlShm);
delegate_noop!(Inner: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Inner: ignore wl_region::WlRegion);
delegate_noop!(Inner: ignore wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(Inner: ignore ZxdgDecorationManagerV1);
delegate_noop!(Inner: ignore WpFractionalScaleManagerV1);
delegate_noop!(Inner: ignore WpViewporter);
delegate_noop!(Inner: ignore WpViewport);
delegate_noop!(Inner: ignore WpCursorShapeManagerV1);
delegate_noop!(Inner: ignore WpCursorShapeDeviceV1);
delegate_noop!(Inner: ignore ZwpTextInputManagerV3);
delegate_noop!(Inner: ignore ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(Inner: ignore XdgActivationV1);
delegate_noop!(Inner: ignore ZxdgExporterV2);

/// Implements the handling of events with a closure.
macro_rules! on {
    ($proxy:ty, $data:ty, $f:expr) => {
        impl Dispatch<$proxy, $data> for Inner {
            fn event(
                i: &mut Self,
                proxy: &$proxy,
                event: <$proxy as Proxy>::Event,
                data: &$data,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                let f: fn(&mut Inner, &$proxy, <$proxy as Proxy>::Event, &$data) = $f;
                f(i, proxy, event, data);
            }
        }
    };
}

on!(XdgWmBase, (), |_, base, e, _| {
    if let xdg_wm_base::Event::Ping { serial } = e {
        base.pong(serial);
    }
});

on!(wl_output::WlOutput, (), |i, output, e, _| {
    if let wl_output::Event::Scale { factor } = e {
        i.outputs.insert(output.clone(), factor);
        for id in i.windows.iter().map(|w| w.id).collect::<Vec<_>>() {
            i.update_scale(id);
        }
    }
});

on!(wl_surface::WlSurface, (), |i, surface, e, _| {
    let Some(w) = i.windows.iter_mut().find(|w| w.surface == *surface) else { return };
    let id = w.id;
    match e {
        wl_surface::Event::Enter { output } => w.outputs.push(output),
        wl_surface::Event::Leave { output } => w.outputs.retain(|o| *o != output),
        wl_surface::Event::PreferredBufferScale { factor } => w.whole = factor,
        _ => return,
    }
    i.update_scale(id);
});

on!(WpFractionalScaleV1, WindowId, |i, _, e, id| {
    if let wp_fractional_scale_v1::Event::PreferredScale { scale } = e
        && let Some(w) = i.window(*id)
        && w.placement.scale != scale as f32 / 120.0
    {
        w.placement.scale = scale as f32 / 120.0;
        if w.placed {
            i.emit_place(*id);
        }
    }
});

on!(wl_callback::WlCallback, WindowId, |i, _, _, id| {
    if let Some(w) = i.window(*id) {
        w.waiting = false;
        i.load_keys();
        i.events.push(Event::Frame(*id));
    }
});

on!(wl_buffer::WlBuffer, (WindowId, u64), |i, _, e, (window, id)| {
    if let wl_buffer::Event::Release = e
        && let Some(w) = i.window(*window)
        && let Some(b) = w.buffers.iter_mut().find(|b| b.id == *id)
    {
        b.busy = false;
    }
});

on!(XdgToplevel, WindowId, |i, _, e, id| match e {
    xdg_toplevel::Event::Configure { width, height, states } => {
        let bounds = i.bounds;
        let Some(w) = i.window(*id) else { return };
        let states: Vec<u32> = states.as_chunks::<4>().0.iter().map(|s| u32::from_ne_bytes(*s)).collect();
        let is = |s: State| states.contains(&(s as u32));
        let p = &mut w.placement;
        (p.maximized, p.full_screen) = (is(State::Maximized), is(State::Fullscreen));
        let tiled = [State::TiledLeft, State::TiledTop, State::TiledRight, State::TiledBottom].map(is);
        (p.tiled, p.loose) = (tiled.contains(&true), tiled.map(|t| !t));
        let free = !p.maximized && !p.full_screen && !p.tiled;
        if width > 0 && height > 0 {
            p.size = (width as f32, height as f32);
            if free {
                w.free = p.size;
            }
        } else {
            p.size = w.free;
            if bounds.0 > 0 && bounds.1 > 0 {
                // The first size may be larger than the screen.
                p.size = (p.size.0.min(bounds.0 as f32), p.size.1.min(bounds.1 as f32));
            }
        }
        p.size = (p.size.0.round().max(64.0), p.size.1.round().max(64.0));
    }
    xdg_toplevel::Event::ConfigureBounds { width, height } => i.bounds = (width, height),
    xdg_toplevel::Event::WmCapabilities { capabilities } => {
        let Some(w) = i.window(*id) else { return };
        let all = capabilities.as_chunks::<4>().0;
        let can = |c: WmCapabilities| all.iter().any(|b| u32::from_ne_bytes(*b) == c as u32);
        w.placement.no_minimize = !can(WmCapabilities::Minimize);
        w.placement.no_maximize = !can(WmCapabilities::Maximize);
    }
    xdg_toplevel::Event::Close => i.events.push(Event::Close(*id)),
    _ => {}
});

on!(ZxdgToplevelDecorationV1, WindowId, |i, _, e, id| {
    if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = e
        && let Some(w) = i.window(*id)
    {
        w.placement.system_bar = mode == WEnum::Value(Mode::ServerSide);
    }
});

on!(XdgSurface, WindowId, |i, _, e, id| {
    if let xdg_surface::Event::Configure { serial } = e
        && let Some(w) = i.window(*id)
    {
        w.serial = Some(serial);
        i.emit_place(*id);
    }
});

on!(ZxdgExportedV2, WindowId, |i, _, e, id| {
    if let zxdg_exported_v2::Event::Handle { handle } = e
        && let Some(x) = i.window(*id).and_then(|w| w.exported.as_mut())
    {
        x.1 = handle;
    }
});

on!(XdgActivationTokenV1, (), |i, _, e, _| {
    if let xdg_activation_token_v1::Event::Done { token } = e {
        i.token = Some(token);
    }
});

on!(wl_seat::WlSeat, (), |i, seat, e, _| {
    let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e else { return };
    let has = |x| c.contains(x);
    if has(wl_seat::Capability::Pointer) && i.mouse.pointer.is_none() {
        let p = seat.get_pointer(&i.q, ());
        i.mouse.shape_device = i.globals.shapes.as_ref().map(|s| s.get_pointer(&p, &i.q, ()));
        i.mouse.pointer = Some(p);
    } else if !has(wl_seat::Capability::Pointer)
        && let Some(p) = i.mouse.pointer.take()
    {
        if let Some(d) = i.mouse.shape_device.take() {
            d.destroy();
        }
        if p.version() >= 3 {
            p.release();
        }
        i.mouse.over = None;
    }
    if has(wl_seat::Capability::Keyboard) && i.keyboard.is_none() {
        i.keyboard = Some(seat.get_keyboard(&i.q, ()));
    } else if !has(wl_seat::Capability::Keyboard)
        && let Some(k) = i.keyboard.take()
    {
        if k.version() >= 3 {
            k.release();
        }
        i.repeating = None;
    }
    if has(wl_seat::Capability::Touch) && i.touch.is_none() {
        i.touch = Some(seat.get_touch(&i.q, ()));
    } else if !has(wl_seat::Capability::Touch)
        && let Some(t) = i.touch.take()
        && t.version() >= 3
    {
        t.release();
    }
});

on!(wl_pointer::WlPointer, (), |i, pointer, e, _| {
    use wl_pointer::{Axis, AxisSource, ButtonState, Event as E};
    match e {
        E::Enter { serial, surface, surface_x, surface_y } => {
            let Some(id) = i.window_of(&surface).map(|w| w.id) else { return };
            (i.mouse.over, i.mouse.entered, i.mouse.at) = (Some(id), serial, (surface_x, surface_y));
            i.apply_cursor();
            i.mouse_moved();
        }
        E::Leave { .. } => {
            if let Some(id) = i.mouse.over.take() {
                i.events.push(Event::Left(id));
            }
        }
        E::Motion { surface_x, surface_y, .. } => {
            i.mouse.at = (surface_x, surface_y);
            i.mouse_moved();
        }
        E::Button { serial, time, button, state } => {
            let button = match button {
                0x110 => Button::Left,
                0x111 => Button::Right,
                0x112 => Button::Middle,
                0x113 | 0x116 => Button::Back,
                0x114 | 0x115 => Button::Forward,
                _ => return,
            };
            let held = i.held();
            i.serial = serial;
            let Some((id, at)) = i.mouse_place() else { return };
            if state == WEnum::Value(ButtonState::Pressed) {
                i.mouse.pressed = serial;
                i.forget_partial();
                i.events.push(Event::Pressed(id, at, button, held, time));
            } else {
                i.events.push(Event::Released(id, at, button, held));
            }
        }
        E::Axis { axis, value, .. } => {
            match axis {
                WEnum::Value(Axis::HorizontalScroll) => i.mouse.scroll.0 += value as f32,
                _ => i.mouse.scroll.1 += value as f32,
            }
            if pointer.version() < 5 {
                i.mouse_done();
            }
        }
        E::AxisSource { axis_source } => {
            i.mouse.fingers = axis_source == WEnum::Value(AxisSource::Finger);
        }
        E::AxisStop { .. } => i.mouse.stopped = true,
        E::AxisDiscrete { axis, discrete } => match axis {
            WEnum::Value(Axis::HorizontalScroll) => i.mouse.steps.0 += discrete as f32,
            _ => i.mouse.steps.1 += discrete as f32,
        },
        E::AxisValue120 { axis, value120 } => match axis {
            WEnum::Value(Axis::HorizontalScroll) => i.mouse.steps.0 += value120 as f32 / 120.0,
            _ => i.mouse.steps.1 += value120 as f32 / 120.0,
        },
        E::Frame => i.mouse_done(),
        _ => {}
    }
});

on!(wl_touch::WlTouch, (), |i, _, e, _| match e {
    wl_touch::Event::Down { serial, time, surface, id, x, y } => {
        i.serial = serial;
        if let Some(window) = i.window_of(&surface).map(|w| w.id).filter(|_| i.finger.is_none()) {
            i.finger = Some(Finger { window, id, from: (x, y), at: (x, y), moved: false, time });
        }
    }
    wl_touch::Event::Motion { id, x, y, .. } => {
        let Some(f) = i.finger.as_mut().filter(|f| f.id == id) else { return };
        f.moved |= (x - f.from.0).hypot(y - f.from.1) > 10.0;
        if f.moved {
            let by = ((x - f.at.0) as f32, (y - f.at.1) as f32);
            f.at = (x, y);
            let (window, from) = (f.window, f.from);
            if let Some(at) = i.window(window).map(|w| w.point(from)) {
                i.events.push(Event::Scrolled(window, at, by, 0));
            }
        }
    }
    wl_touch::Event::Up { id, .. } => {
        let Some(f) = i.finger.take_if(|f| f.id == id) else { return };
        let Some(at) = i.window(f.window).map(|w| w.point(f.from)) else { return };
        if f.moved {
            i.events.push(Event::Scrolled(f.window, at, (0.0, 0.0), 0));
        } else {
            i.events.push(Event::Moved(f.window, at, 0));
            i.events.push(Event::Pressed(f.window, at, Button::Left, 0, f.time));
            i.events.push(Event::Released(f.window, at, Button::Left, 0));
            i.events.push(Event::Left(f.window));
        }
    }
    wl_touch::Event::Cancel => i.finger = None,
    _ => {}
});

on!(wl_keyboard::WlKeyboard, (), |i, _, e, _| {
    use wl_keyboard::{Event as E, KeyState};
    match e {
        E::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
            // Safety: the size is that of the file, and the text is copied.
            let text = unsafe {
                let len = size as usize;
                let (read, kind) = (libc::PROT_READ, libc::MAP_PRIVATE);
                let at = libc::mmap(std::ptr::null_mut(), len, read, kind, fd.as_raw_fd(), 0);
                if at == libc::MAP_FAILED {
                    return;
                }
                let text = std::slice::from_raw_parts(at.cast::<u8>(), len).to_vec();
                libc::munmap(at, len);
                text
            };
            i.layout = Some((text, [0; 4]));
        }
        E::Enter { serial, surface, .. } => {
            i.serial = serial;
            i.focus = i.window_of(&surface).map(|w| w.id);
            if let Some(id) = i.focus {
                i.events.push(Event::Focus(id, true));
            }
        }
        E::Leave { .. } => {
            i.repeating = None;
            i.forget_partial();
            if let Some(id) = i.focus.take() {
                i.events.push(Event::Focus(id, false));
            }
        }
        E::Key { serial, key, state, .. } => {
            i.serial = serial;
            let code = key + 8;
            i.load_keys();
            if state == WEnum::Value(KeyState::Pressed) {
                let repeats = i.keys.as_ref().is_some_and(|k| k.repeats(code)) && !i.repeat.1.is_zero();
                if repeats {
                    i.repeating = Some((code, Instant::now() + i.repeat.0));
                }
                i.key_down(code);
            } else {
                i.repeating.take_if(|r| r.0 == code);
                if let Some(id) = i.focus.filter(|_| i.keys.as_ref().is_some_and(|k| k.is_control(code))) {
                    i.events.push(Event::ControlUp(id));
                }
            }
        }
        E::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
            if let Some((_, m)) = &mut i.layout {
                *m = [mods_depressed, mods_latched, mods_locked, group];
            } else if let Some(k) = &mut i.keys {
                k.set_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
        }
        E::RepeatInfo { rate, delay } => {
            let between = if rate > 0 { Duration::from_secs(1) / rate as u32 } else { Duration::ZERO };
            i.repeat = (Duration::from_millis(delay.max(1) as u64), between);
        }
        _ => {}
    }
});

on!(ZwpTextInputV3, (), |i, _, e, _| {
    use zwp_text_input_v3::Event as E;
    match e {
        E::Enter { surface } => {
            i.typing.over = i.window_of(&surface).map(|w| w.id);
            i.typing.enabled = false;
            i.set_typing();
        }
        E::Leave { .. } => {
            if let (Some(id), true) = (i.typing.over.take(), std::mem::take(&mut i.typing.is_composing)) {
                i.events.push(Event::Composed(id, String::new(), 0..0));
            }
            i.typing.enabled = false;
        }
        E::PreeditString { text, cursor_begin, cursor_end } => {
            i.typing.composed = Some((text.unwrap_or_default(), cursor_begin, cursor_end));
        }
        E::CommitString { text } => i.typing.committed = text,
        E::DeleteSurroundingText { before_length, after_length } => {
            i.typing.delete = (before_length, after_length);
        }
        E::Done { .. } => {
            let Some(id) = i.typing.over else { return };
            let was = i.typing.is_composing;
            i.typing.delete = (0, 0);
            if let Some(text) = i.typing.committed.take().filter(|t| !t.is_empty()) {
                i.events.push(Event::Committed(id, text));
            }
            let (text, from, to) = i.typing.composed.take().unwrap_or_default();
            i.typing.is_composing = !text.is_empty();
            if was || i.typing.is_composing {
                let at = |v: i32| (v.max(0) as usize).min(text.len());
                let range = at(from)..at(to).max(at(from));
                i.events.push(Event::Composed(id, text, range));
            }
        }
        _ => {}
    }
});

on!(wl_data_offer::WlDataOffer, (), |i, offer, e, _| {
    if let wl_data_offer::Event::Offer { mime_type } = e
        && let Some(o) = i.offers.iter_mut().find(|o| o.offer == *offer)
    {
        o.types.push(mime_type);
    }
});

on!(ZwpPrimarySelectionOfferV1, (), |i, offer, e, _| {
    if let zwp_primary_selection_offer_v1::Event::Offer { mime_type } = e
        && let Some(o) = i.primary_offers.iter_mut().find(|o| o.offer == *offer)
    {
        o.types.push(mime_type);
    }
});

impl Dispatch<wl_data_device::WlDataDevice, ()> for Inner {
    fn event(
        i: &mut Self,
        _: &wl_data_device::WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event as E;
        match e {
            E::DataOffer { id } => i.offers.push(Offer { offer: id, types: vec![] }),
            E::Selection { id } => {
                i.copied = id;
                i.drop_offers();
            }
            E::Enter { serial, surface, x, y, id: Some(offer) } => {
                let Some((id, at)) = i.window_of(&surface).map(|w| (w.id, w.point((x, y)))) else { return };
                let kind = i.type_of(&offer);
                offer.accept(serial, kind.clone());
                let action = if kind.as_deref() == Some(TAB) { DndAction::Move } else { DndAction::Copy };
                offer.set_actions(if kind.is_some() { action } else { DndAction::None }, action);
                i.incoming = Some((id, offer, at, kind));
                i.dragged_over();
            }
            E::Motion { x, y, .. } => {
                let Some(id) = i.incoming.as_ref().map(|x| x.0) else { return };
                if let (Some(at), Some(x)) = (i.window(id).map(|w| w.point((x, y))), &mut i.incoming) {
                    x.2 = at;
                }
                i.dragged_over();
            }
            E::Leave => {
                i.incoming = None;
                i.drop_offers();
                if let Some(d) = i.drag.as_mut().filter(|d| !d.dropped) {
                    d.over = None;
                    i.events.push(Event::DraggedOver(None));
                }
            }
            E::Drop => {
                let Some((id, offer, at, kind)) = i.incoming.take() else { return };
                let own = i.drag.as_mut().map(|d| {
                    d.dropped = true;
                    d.what.clone()
                });
                match kind.as_deref() {
                    Some(TAB) | None => {}
                    // Nobody else could write what we would wait for.
                    Some(_) if let Some(Dragged::File(f)) = own => {
                        i.events.push(Event::Dropped(id, at, vec![f], None));
                    }
                    Some(kind) => {
                        let bytes = i.receive(|fd| offer.receive(kind.to_owned(), fd)).unwrap_or_default();
                        let (files, text) = dropped(&bytes, kind == FILES);
                        i.events.push(Event::Dropped(id, at, files, text));
                    }
                }
                if kind.is_some() {
                    offer.finish();
                }
                i.drop_offers();
            }
            _ => {}
        }
    }

    event_created_child!(Inner, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Inner {
    /// Our own tab is above one of the windows.
    fn dragged_over(&mut self) {
        let Some((id, _, at, Some(kind))) = &self.incoming else { return };
        if kind != TAB {
            return;
        }
        let over = Some((*id, *at));
        if let Some(d) = &mut self.drag {
            d.over = over;
            self.events.push(Event::DraggedOver(over));
        }
    }
}

on!(wl_data_source::WlDataSource, (), |i, source, e, _| {
    use wl_data_source::Event as E;
    let is_drag = i.drag.as_ref().is_some_and(|d| d.source == *source);
    match e {
        E::Send { mime_type, fd } => {
            let text = match &i.drag {
                Some(Drag { what: Dragged::File(f), .. }) if is_drag => match mime_type == FILES {
                    true => remex_config::file_url(f) + "\r\n",
                    false => f.to_string_lossy().into_owned(),
                },
                _ if is_drag => String::new(),
                _ => i.own_copied.as_ref().filter(|o| o.0 == *source).map_or(String::new(), |o| o.1.clone()),
            };
            send(fd, text);
        }
        E::DndFinished if is_drag => i.end_drag(false),
        E::Cancelled if is_drag => i.end_drag(true),
        E::Cancelled => {
            i.own_copied.take_if(|o| o.0 == *source);
            source.destroy();
        }
        _ => {}
    }
});

impl Dispatch<ZwpPrimarySelectionDeviceV1, ()> for Inner {
    fn event(
        i: &mut Self,
        _: &ZwpPrimarySelectionDeviceV1,
        e: zwp_primary_selection_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_primary_selection_device_v1::Event as E;
        match e {
            E::DataOffer { offer } => i.primary_offers.push(Offer { offer, types: vec![] }),
            E::Selection { id } => {
                i.selected = id;
                i.primary_offers.retain(|o| {
                    let keep = Some(&o.offer) == i.selected.as_ref();
                    if !keep {
                        o.offer.destroy();
                    }
                    keep
                });
            }
            _ => {}
        }
    }

    event_created_child!(Inner, ZwpPrimarySelectionDeviceV1, [
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => (ZwpPrimarySelectionOfferV1, ()),
    ]);
}

on!(ZwpPrimarySelectionSourceV1, (), |i, source, e, _| match e {
    zwp_primary_selection_source_v1::Event::Send { fd, .. } => {
        let own = i.own_selected.as_ref().filter(|o| o.0 == *source);
        send(fd, own.map_or(String::new(), |o| o.1.clone()));
    }
    zwp_primary_selection_source_v1::Event::Cancelled => {
        i.own_selected.take_if(|o| o.0 == *source);
        source.destroy();
    }
    _ => {}
});
