//! Windows and input with X11.

mod boards;
mod drag;
mod method;

use crate::display::{Board, Display, Dragged, Edge, Event, Placement, Point, Shape, WHEEL, Wanted};
use crate::keys::{Keyboard, Pressed};
use crate::memory::Memory;
use boards::Boards;
use drag::{Drag, Incoming};
use method::Method;
use remex_editor::WindowId;
use remex_editor::keymap::mods;
use remex_raster::{Area, Canvas, Frame, Raster, Shown};
use remex_ui::{Button, Rect, Scene};
use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsRawFd, RawFd};
use std::rc::Rc;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::properties::{WmHints, WmHintsState, WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::protocol::{Event as X, randr, shm, sync, xfixes, xinput, xkb};
use x11rb::resource_manager::{Database, new_from_default};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS, WM_DELETE_WINDOW, WM_CHANGE_STATE, WM_CLIENT_MACHINE,
        _NET_SUPPORTED, _NET_SUPPORTING_WM_CHECK, _NET_ACTIVE_WINDOW,
        _NET_WM_NAME, _NET_WM_PID, _NET_WM_ICON, _NET_WM_PING, _NET_WM_USER_TIME, _NET_STARTUP_ID,
        _NET_STARTUP_INFO_BEGIN, _NET_STARTUP_INFO,
        _NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_TYPE_NORMAL, _NET_WM_WINDOW_TYPE_DND,
        _NET_WM_STATE, _NET_WM_STATE_MAXIMIZED_VERT, _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_FULLSCREEN, _NET_WM_STATE_HIDDEN,
        _NET_WM_SYNC_REQUEST, _NET_WM_SYNC_REQUEST_COUNTER, _NET_WM_MOVERESIZE,
        _MOTIF_WM_HINTS, _GTK_FRAME_EXTENTS, _GTK_EDGE_CONSTRAINTS, _GTK_SHOW_WINDOW_MENU,
        CLIPBOARD, CLIPBOARD_MANAGER, SAVE_TARGETS, TARGETS, MULTIPLE, TIMESTAMP, INCR, ATOM_PAIR,
        UTF8_STRING, TEXT, REMEX_SELECTION,
        TEXT_PLAIN_UTF8: b"text/plain;charset=utf-8",
        TEXT_PLAIN: b"text/plain",
        URI_LIST: b"text/uri-list",
        XdndAware, XdndEnter, XdndPosition, XdndStatus, XdndLeave, XdndDrop, XdndFinished,
        XdndSelection, XdndTypeList, XdndActionCopy, XdndActionPrivate,
    }
}

/// What the picture of a window is drawn into.
struct Buffer {
    memory: Memory,
    /// Known to the server, unless it runs on another computer.
    shared: Option<shm::Seg>,
    size: (usize, usize),
    shown: Shown,
    /// The server still reads it.
    busy: bool,
}

struct Window {
    id: WindowId,
    x: WindowX,
    gc: Gcontext,
    /// All of it with the shadow, in pixels.
    size: (u16, u16),
    placement: Placement,
    counter: sync::Counter,
    /// Told to the server after the next picture.
    sync: Option<sync::Int64>,
    buffer: Option<Buffer>,
    /// When the next frame may be drawn, if one was asked for.
    due: Option<Instant>,
    /// What was told about its place last.
    told: Option<Placement>,
    seen: bool,
    margin: Option<[u32; 4]>,
}

/// A window as the server knows it.
type WindowX = u32;

/// How far the wheels of a device are, as it counts them.
#[derive(Clone, Copy)]
struct Wheel {
    number: u16,
    across: bool,
    step: f64,
    last: Option<f64>,
}

pub struct X11 {
    c: Rc<RustConnection>,
    screen: usize,
    root: WindowX,
    a: Atoms,
    visual: Visualid,
    depth: u8,
    colors: Colormap,
    /// What the window manager can do.
    supported: Vec<Atom>,
    composited: bool,
    composite_selection: Atom,
    shares: bool,
    database: Database,
    scale: f32,
    /// Between two frames.
    interval: Duration,
    windows: Vec<Window>,
    out: Vec<Event>,
    /// Events that came while something else was waited for.
    pending: VecDeque<X>,
    time: Timestamp,
    keys: Option<Keyboard>,
    /// The layout has to be read anew.
    stale_keys: bool,
    warm: bool,
    focus: Option<WindowId>,
    wheels: HashMap<u16, Vec<Wheel>>,
    root_at: (i16, i16),
    /// Where the last button was pressed.
    pressed_at: (i16, i16),
    held_button: u32,
    cursors: Option<x11rb::cursor::Handle>,
    cursor_ids: HashMap<Shape, Cursor>,
    shape: Shape,
    boards: Boards,
    incoming: Option<Incoming>,
    drag: Option<Drag>,
    method: Option<Method>,
    asked_method: bool,
    /// Owned by the input method that was asked for.
    method_selection: Atom,
    gone: bool,
}

type Any<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The point in a window or on the screen, from the fractions of the extension.
fn whole(v: i32) -> f64 {
    v as f64 / 65536.0
}

fn held(state: u16) -> u8 {
    let bits = [(1, mods::SHIFT), (4, mods::CTRL), (8, mods::ALT), (64, mods::SUPER)];
    bits.into_iter().fold(0, |all, (bit, m)| if state & bit != 0 { all | m } else { all })
}

fn scale_of(d: &Database) -> f32 {
    let dpi = d.get_value::<f32>("Xft.dpi", "").ok().flatten();
    let set = std::env::var("GDK_SCALE").ok().and_then(|s| s.parse().ok());
    let scale = dpi.map_or(1.0, |d| d / 96.0).max(set.unwrap_or(1.0));
    // Steps that keep lines sharp.
    ((scale * 8.0).round() / 8.0).clamp(1.0, 4.0)
}

impl X11 {
    pub fn new() -> Option<X11> {
        X11::connect().inspect_err(|e| eprintln!("remex: {e}")).ok()
    }

    fn connect() -> Any<X11> {
        let (c, screen) = RustConnection::connect(None)?;
        // Asks for everything before it waits for the first answer.
        let extensions = [
            shm::X11_EXTENSION_NAME,
            sync::X11_EXTENSION_NAME,
            xfixes::X11_EXTENSION_NAME,
            xinput::X11_EXTENSION_NAME,
            xkb::X11_EXTENSION_NAME,
            randr::X11_EXTENSION_NAME,
        ];
        for e in extensions {
            c.prefetch_extension_information(e)?;
        }
        let atoms = Atoms::new(&c)?;
        let s = &c.setup().roots[screen];
        let root = s.root;
        let selection = c.intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?;
        let watch = EventMask::PROPERTY_CHANGE;
        c.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(watch))?;
        let argb = s.allowed_depths.iter().filter(|d| d.depth == 32).flat_map(|d| &d.visuals);
        let argb = argb.into_iter().find(|v| v.class == VisualClass::TRUE_COLOR && v.red_mask == 0xFF_0000);
        let (visual, depth) = argb.map_or((s.root_visual, s.root_depth), |v| (v.visual_id, 32));
        let colors = c.generate_id()?;
        c.create_colormap(ColormapAlloc::NONE, colors, root, visual)?;

        let a = atoms.reply()?;
        let composite_selection = selection.reply()?.atom;
        let supported = c.get_property(false, root, a._NET_SUPPORTED, AtomEnum::ATOM, 0, 4096)?;
        let owner = c.get_selection_owner(composite_selection)?;
        let database = new_from_default(&c)?;
        // Without the first the server has no smooth scrolling, without the
        // others windows only lose a little comfort.
        xinput::xi_query_version(&c, 2, 2)?.reply()?;
        let shares = shm::query_version(&c)?;
        let _ = xkb::use_extension(&c, 1, 0)?.reply();
        let _ = xfixes::query_version(&c, 5, 0)?.reply();
        let _ = sync::initialize(&c, 3, 1)?.reply();
        let mask = xfixes::SelectionEventMask::SET_SELECTION_OWNER
            | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
            | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE;
        let _ = xfixes::select_selection_input(&c, root, composite_selection, mask);
        let both = xkb::EventType::NEW_KEYBOARD_NOTIFY | xkb::EventType::MAP_NOTIFY;
        let device = u16::from(xkb::ID::USE_CORE_KBD);
        let parts = xkb::MapPart::KEY_SYMS | xkb::MapPart::KEY_TYPES | xkb::MapPart::MODIFIER_MAP;
        let none = xkb::EventType::from(0u16);
        let _ = xkb::select_events(&c, device, none, both, parts, parts, &Default::default());
        let boards = Boards::new(&c, root)?;
        let scale = scale_of(&database);
        let shares = shares.reply().is_ok_and(|v| (v.major_version, v.minor_version) >= (1, 2));
        Ok(X11 {
            supported: supported.reply()?.value32().map_or(vec![], |v| v.collect()),
            composited: owner.reply()?.owner != NONE,
            c: Rc::new(c),
            screen,
            root,
            a,
            visual,
            depth,
            colors,
            composite_selection,
            shares,
            database,
            scale,
            interval: Duration::from_micros(16_600),
            windows: vec![],
            out: vec![],
            pending: VecDeque::new(),
            time: CURRENT_TIME,
            keys: None,
            stale_keys: true,
            warm: false,
            focus: None,
            wheels: HashMap::new(),
            root_at: (0, 0),
            pressed_at: (0, 0),
            held_button: 0,
            cursors: None,
            cursor_ids: HashMap::new(),
            shape: Shape::Arrow,
            boards,
            incoming: None,
            drag: None,
            method: None,
            asked_method: false,
            method_selection: 0,
            gone: false,
        })
    }

    fn window(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn find(&mut self, x: WindowX) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.x == x)
    }

    fn can(&self, a: Atom) -> bool {
        self.supported.contains(&a)
    }

    fn has_shadows(&self) -> bool {
        self.composited && self.depth == 32 && self.can(self.a._GTK_FRAME_EXTENTS)
    }

    /// Asks the window manager for something.
    fn ask(&self, x: WindowX, kind: Atom, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, x, kind, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let _ = self.c.send_event(false, self.root, mask, message);
        let _ = self.c.flush();
    }

    fn set_state(&self, id: WindowId, on: bool, first: Atom, second: Atom) {
        if let Some(w) = self.windows.iter().find(|w| w.id == id) {
            self.ask(w.x, self.a._NET_WM_STATE, [on as u32, first, second, 1, 0]);
        }
    }

    /// What takes time but is not needed for the first picture.
    fn warm_up(&mut self) {
        self.warm = true;
        self.interval = self.find_interval().unwrap_or(self.interval);
        self.find_wheels();
        self.load_keys();
    }

    fn load_keys(&mut self) {
        if !std::mem::take(&mut self.stale_keys) {
            return;
        }
        let mut keys = self.keys.take().or_else(Keyboard::new);
        if let Some(k) = &mut keys
            && !k.load_x11()
        {
            // Else the names of the layouts have to do.
            let names = self.c.intern_atom(false, b"_XKB_RULES_NAMES").ok().and_then(|a| a.reply().ok());
            let get = |a: Atom| {
                self.c.get_property(false, self.root, a, AtomEnum::STRING, 0, 1024).ok()?.reply().ok()
            };
            let value = names.and_then(|a| get(a.atom)).map_or(vec![], |p| p.value);
            let names: Vec<_> =
                value.split(|b| *b == 0).map(|n| String::from_utf8_lossy(n).into_owned()).collect();
            if !k.load_names(&names) {
                k.load_names(&[]);
            }
        }
        self.keys = keys;
    }

    /// The time between frames on the fastest screen.
    fn find_interval(&self) -> Option<Duration> {
        let r = randr::get_screen_resources_current(&*self.c, self.root).ok()?.reply().ok()?;
        let of = |crtc| randr::get_crtc_info(&*self.c, crtc, r.config_timestamp).ok();
        let used: Vec<_> = r.crtcs.iter().filter_map(|c| of(*c)).collect();
        let used = used.into_iter().filter_map(|c| c.reply().ok()).map(|c| c.mode);
        let rate = |mode| {
            let m = r.modes.iter().find(|m| m.id == mode)?;
            let all = m.htotal as f64 * m.vtotal as f64;
            (all > 0.0).then(|| m.dot_clock as f64 / all)
        };
        let fastest = used.filter_map(rate).fold(0.0, f64::max);
        (30.0..=1000.0).contains(&fastest).then(|| Duration::from_secs_f64(1.0 / fastest))
    }

    /// Learns which of the numbers of a device count its wheels.
    fn find_wheels(&mut self) {
        let Ok(Ok(all)) = xinput::xi_query_device(&*self.c, 0u16).map(|c| c.reply()) else { return };
        self.wheels.clear();
        let float = |v: xinput::Fp3232| v.integral as f64 + v.frac as f64 / 4294967296.0;
        for d in all.infos {
            let now = |number: u16| {
                let mut all = d.classes.iter().filter_map(|c| c.data.as_valuator());
                all.find(|v| v.number == number).map(|v| float(v.value))
            };
            let wheel = |c: &xinput::DeviceClass| {
                let s = c.data.as_scroll()?;
                let step = float(s.increment);
                let across = s.scroll_type == xinput::ScrollType::HORIZONTAL;
                (step != 0.0).then_some(Wheel { number: s.number, across, step, last: now(s.number) })
            };
            let wheels: Vec<_> = d.classes.iter().filter_map(wheel).collect();
            if !wheels.is_empty() {
                self.wheels.insert(d.deviceid, wheels);
            }
        }
    }

    /// How far the wheels moved, in steps to the right and down.
    fn wheel_steps(&mut self, e: &xinput::ButtonPressEvent) -> (f64, f64) {
        let mut by = (0.0, 0.0);
        let Some(wheels) = self.wheels.get_mut(&e.sourceid) else { return by };
        let bits = e.valuator_mask.iter().enumerate();
        let numbers =
            bits.flat_map(|(i, m)| (0..32).filter(move |b| m >> b & 1 != 0).map(move |b| i * 32 + b));
        for (number, v) in numbers.zip(&e.axisvalues) {
            let v = v.integral as f64 + v.frac as f64 / 4294967296.0;
            if let Some(w) = wheels.iter_mut().find(|w| w.number as usize == number) {
                let steps = w.last.replace(v).map_or(0.0, |last| (v - last) / w.step);
                if w.across { by.0 += steps } else { by.1 += steps }
            }
        }
        by
    }

    /// From pixels of a window to a point in its contents.
    fn point(&mut self, x: WindowX, at: (f64, f64)) -> Option<(WindowId, Point)> {
        let w = self.find(x)?;
        let (m, s) = (w.placement.margin(), w.placement.scale);
        Some((w.id, (at.0 as f32 / s - m[0], at.1 as f32 / s - m[1])))
    }

    /// Finds out how a window is on the screen, after its size or state changed.
    fn place(&mut self, n: usize) {
        let (scale, shadow) = (self.scale, self.has_shadows());
        // Those that only tile windows know neither.
        let no_buttons = !self.can(self.a._NET_WM_STATE_MAXIMIZED_VERT);
        let w = &mut self.windows[n];
        let p = &mut w.placement;
        (p.scale, p.shadow) = (scale, shadow);
        (p.no_minimize, p.no_maximize) = (no_buttons, no_buttons);
        let m = p.margin();
        let side = |all: u16, a: f32, b: f32| ((all as f32 / scale) - a - b).max(1.0);
        p.size = (side(w.size.0, m[0], m[2]), side(w.size.1, m[1], m[3]));
        // Told before the next picture, so both change at once.
        let extents = m.map(|v| (v * scale).round() as u32);
        let extents = if shadow { extents } else { [0; 4] };
        let was = w.margin.replace(extents);
        if was != Some(extents) {
            let [l, t, r, b] = p.margin().map(|v| (v * scale).round() as i32);
            let hints = WmSizeHints {
                min_size: Some(((320.0 * scale) as i32 + l + r, (200.0 * scale) as i32 + t + b)),
                win_gravity: Some(Gravity::STATIC),
                ..WmSizeHints::new()
            };
            // The first ones also have the size and the place.
            if was.is_some() {
                let _ = hints.set_normal_hints(&*self.c, w.x);
            }
        }
        if was != Some(extents) && (shadow || was.is_some_and(|m| m != [0; 4])) {
            let kind = self.a._GTK_FRAME_EXTENTS;
            // Left, right, top and bottom.
            let extents = [extents[0], extents[2], extents[1], extents[3]];
            let _ = self.c.change_property32(PropMode::REPLACE, w.x, kind, AtomEnum::CARDINAL, &extents);
        }
        if w.told.replace(*p) != Some(*p) {
            self.out.push(Event::Placed(w.id, *p));
        }
    }

    fn read_state(&mut self, n: usize) {
        let x = self.windows[n].x;
        let get = |p: Atom, kind: AtomEnum| self.c.get_property(false, x, p, kind, 0, 64);
        let (state, edges) = (
            get(self.a._NET_WM_STATE, AtomEnum::ATOM),
            get(self.a._GTK_EDGE_CONSTRAINTS, AtomEnum::CARDINAL),
        );
        let (Ok(Ok(state)), Ok(edges)) = (state.map(|c| c.reply()), edges) else { return };
        let state: Vec<u32> = state.value32().map_or(vec![], |v| v.collect());
        let edges = edges.reply().ok().and_then(|e| e.value32()?.next()).unwrap_or(0);
        let is = |a: Atom| state.contains(&a);
        let (across, down) = (self.a._NET_WM_STATE_MAXIMIZED_HORZ, self.a._NET_WM_STATE_MAXIMIZED_VERT);
        let (full, seen) = (is(self.a._NET_WM_STATE_FULLSCREEN), !is(self.a._NET_WM_STATE_HIDDEN));
        let w = &mut self.windows[n];
        let p = &mut w.placement;
        (p.maximized, p.full_screen) = (is(across) && is(down), full);
        p.tiled = edges & 0b0101_0101 != 0 || is(across) != is(down);
        // From the top to the right, bottom and left.
        p.loose = [128, 2, 8, 32].map(|bit| edges & bit != 0);
        if std::mem::replace(&mut w.seen, seen) != seen {
            self.out.push(Event::Seen(w.id, seen));
        }
        self.place(n);
    }

    /// Copies parts of a buffer to its window.
    fn put(&self, w: &mut Window, areas: &[Area]) {
        let (depth, x, gc) = (self.depth, w.x, w.gc);
        let Some(b) = &mut w.buffer else { return };
        let (width, height) = b.size;
        for (i, [l, t, aw, ah]) in areas.iter().copied().enumerate() {
            match b.shared {
                Some(seg) => {
                    let last = i + 1 == areas.len();
                    let format = ImageFormat::Z_PIXMAP.into();
                    let _ = shm::put_image(
                        &*self.c,
                        x,
                        gc,
                        width as u16,
                        height as u16,
                        l as u16,
                        t as u16,
                        aw as u16,
                        ah as u16,
                        l as i16,
                        t as i16,
                        depth,
                        format,
                        last,
                        seg,
                        0,
                    );
                    b.busy = true;
                }
                None => {
                    // Requests have a largest size.
                    let rows = (200_000 / (aw * 4)).max(1);
                    for top in (t..t + ah).step_by(rows) {
                        let n = rows.min(t + ah - top);
                        let pixels = b.memory.pixels();
                        let lines = (top..top + n).flat_map(|y| &pixels[y * width + l..][..aw]);
                        let bytes: Vec<u8> = lines.flat_map(|p| p.to_le_bytes()).collect();
                        let _ = self.c.put_image(
                            ImageFormat::Z_PIXMAP,
                            x,
                            gc,
                            aw as u16,
                            n as u16,
                            l as i16,
                            top as i16,
                            0,
                            depth,
                            &bytes,
                        );
                    }
                }
            }
        }
    }

    fn free(&self, b: Buffer) {
        if let Some(seg) = b.shared {
            let _ = shm::detach(&*self.c, seg);
        }
    }

    fn new_buffer(&self, size: (usize, usize)) -> Option<Buffer> {
        // A little more, so that a window that grows can keep it.
        let len = size.0 * size.1;
        let memory = Memory::new(len + len / 4)?;
        let share = || {
            let seg = self.c.generate_id().ok()?;
            let fd = memory.fd().try_clone_to_owned().ok()?;
            shm::attach_fd(&*self.c, seg, fd, true).ok()?.check().ok()?;
            Some(seg)
        };
        let shared = if self.shares { share() } else { None };
        Some(Buffer { shared, memory, size, shown: Shown::default(), busy: false })
    }

    fn cursor(&mut self, shape: Shape) -> Cursor {
        if let Some(c) = self.cursor_ids.get(&shape) {
            return *c;
        }
        let make = |x: &mut X11| -> Any<Cursor> {
            if shape == Shape::None {
                let (pixmap, cursor) = (x.c.generate_id()?, x.c.generate_id()?);
                x.c.create_pixmap(1, pixmap, x.root, 1, 1)?;
                let gc = x.c.generate_id()?;
                x.c.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0))?;
                let dot = Rectangle { x: 0, y: 0, width: 1, height: 1 };
                x.c.poly_fill_rectangle(pixmap, gc, &[dot])?;
                x.c.create_cursor(cursor, pixmap, pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?;
                x.c.free_gc(gc)?;
                x.c.free_pixmap(pixmap)?;
                return Ok(cursor);
            }
            if x.cursors.is_none() {
                x.cursors = Some(x11rb::cursor::Handle::new(&*x.c, x.screen, &x.database)?.reply()?);
            }
            for name in shape.names() {
                let found = x.cursors.as_ref().unwrap().load_cursor(&*x.c, name)?;
                if found != NONE {
                    return Ok(found);
                }
            }
            Ok(NONE)
        };
        let found = make(self).unwrap_or(NONE);
        self.cursor_ids.insert(shape, found);
        found
    }

    /// Waits for an event and keeps all others for later.
    fn wait(&mut self, time: Duration, mut wanted: impl FnMut(&X) -> bool) -> Option<X> {
        let end = Instant::now() + time;
        let _ = self.c.flush();
        loop {
            while let Some(e) = self.c.poll_for_event().ok()? {
                // Others must not wait for us while we wait for them.
                let Some(e) = self.boards_event(e) else { continue };
                if wanted(&e) {
                    return Some(e);
                }
                self.pending.push_back(e);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || !crate::wait_for(self.c.stream().as_raw_fd(), left) {
                return None;
            }
        }
    }

    fn key(&mut self, e: &KeyPressEvent) {
        self.load_keys();
        let (Some(id), Some(keys)) = (self.focus, &mut self.keys) else { return };
        let state = u16::from(e.state) as u32;
        keys.set_modifiers(state & 0xFF, 0, 0, state >> 13 & 3);
        if let Pressed::Key(p) = keys.press(e.detail as u32) {
            self.out.push(Event::Key(id, p));
        }
    }

    fn button(&mut self, e: &xinput::ButtonPressEvent, down: bool) {
        let at = (whole(e.event_x), whole(e.event_y));
        self.root_at = (whole(e.root_x) as i16, whole(e.root_y) as i16);
        let held = held(e.mods.effective as u16);
        let Some((id, p)) = self.point(e.event, at) else { return };
        let button = match e.detail {
            1 => Button::Left,
            2 => Button::Middle,
            3 => Button::Right,
            4..=7 => {
                // Those that come with smooth scrolling were counted already.
                let real = u32::from(e.flags) & u32::from(xinput::PointerEventFlags::POINTER_EMULATED) == 0;
                if down && real {
                    let by =
                        [(0.0, WHEEL), (0.0, -WHEEL), (WHEEL, 0.0), (-WHEEL, 0.0)][e.detail as usize - 4];
                    let by = if held & mods::SHIFT != 0 && by.0 == 0.0 { (by.1, 0.0) } else { by };
                    self.out.push(Event::Scrolled(id, p, by, held));
                }
                return;
            }
            8 => Button::Back,
            9 => Button::Forward,
            _ => return,
        };
        self.held_button = if down { e.detail } else { 0 };
        if down {
            self.pressed_at = self.root_at;
        }
        if self.is_dragging() && !down && button == Button::Left {
            return self.drop_dragged();
        }
        self.out.push(match down {
            true => Event::Pressed(id, p, button, held, e.time),
            false => Event::Released(id, p, button, held),
        });
    }

    fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| !d.dropped)
    }

    fn moved(&mut self, e: &xinput::ButtonPressEvent) {
        self.root_at = (whole(e.root_x) as i16, whole(e.root_y) as i16);
        let steps = self.wheel_steps(e);
        let held = held(e.mods.effective as u16);
        if self.is_dragging() {
            return self.drag_to(self.root_at);
        }
        let Some((id, p)) = self.point(e.event, (whole(e.event_x), whole(e.event_y))) else { return };
        if steps != (0.0, 0.0) {
            let (x, y) = (-steps.0 as f32 * WHEEL, -steps.1 as f32 * WHEEL);
            let by = if held & mods::SHIFT != 0 && x == 0.0 { (y, 0.0) } else { (x, y) };
            self.out.push(Event::Scrolled(id, p, by, held));
        }
        // Many of them come between two frames, and the last one counts.
        if let Some(Event::Moved(last, at, h)) = self.out.last_mut()
            && *last == id
        {
            (*at, *h) = (p, held);
        } else {
            self.out.push(Event::Moved(id, p, held));
        }
    }

    fn event(&mut self, e: X) {
        let Some(e) = self.boards_event(e) else { return };
        let Some(e) = self.method_event(e) else { return };
        match e {
            X::ConfigureNotify(e) => {
                let from_manager = e.response_type & 0x80 != 0;
                let Some(n) = self.windows.iter().position(|w| w.x == e.window) else { return };
                let (w, scale) = (&mut self.windows[n], self.scale as f64);
                let m = w.placement.margin().map(|v| (v as f64 * scale).round());
                let mut corner = Some((e.x, e.y));
                if !from_manager {
                    // Counted from the frame that the window manager drew.
                    let c = self.c.translate_coordinates(w.x, self.root, 0, 0).ok();
                    corner = c.and_then(|c| c.reply().ok()).map(|r| (r.dst_x, r.dst_y));
                }
                w.size = (e.width, e.height);
                if let Some((x, y)) = corner {
                    let at = ((x as f64 + m[0]) / scale, (y as f64 + m[1]) / scale);
                    let id = w.id;
                    self.out.push(Event::At(id, at));
                }
                self.place(n);
            }
            X::MapNotify(e) => {
                // Window managers do not tell where it is if it got its wish.
                let Some(w) = self.windows.iter().find(|w| w.x == e.window) else { return };
                let corner = self.c.translate_coordinates(w.x, self.root, 0, 0).ok();
                if let Some(r) = corner.and_then(|c| c.reply().ok()) {
                    let (m, scale) = (w.placement.margin(), w.placement.scale as f64);
                    let at = |v: i16, m: f32| v as f64 / scale + m as f64;
                    self.out.push(Event::At(w.id, (at(r.dst_x, m[0]), at(r.dst_y, m[1]))));
                }
            }
            X::PropertyNotify(e) if e.window == self.root => {
                self.time = e.time;
                if e.atom == u32::from(AtomEnum::RESOURCE_MANAGER) {
                    self.read_scale();
                } else if e.atom == self.a._NET_SUPPORTED {
                    self.read_supported();
                }
            }
            X::PropertyNotify(e) => {
                self.time = e.time;
                if (e.atom == self.a._NET_WM_STATE || e.atom == self.a._GTK_EDGE_CONSTRAINTS)
                    && let Some(n) = self.windows.iter().position(|w| w.x == e.window)
                {
                    self.read_state(n);
                }
            }
            X::XfixesSelectionNotify(e) if e.selection == self.method_selection => self.methods_changed(),
            X::XfixesSelectionNotify(e) if e.selection == self.composite_selection => {
                self.composited = e.owner != NONE;
                self.replace_all();
            }
            X::Expose(e) => {
                let Some(n) = self.windows.iter().position(|w| w.x == e.window) else { return };
                let mut w = self.windows.swap_remove(n);
                let size = (w.size.0 as usize, w.size.1 as usize);
                if w.buffer.as_ref().is_some_and(|b| b.size == size && b.shown != Shown::default()) {
                    let l = (e.x as usize).min(size.0);
                    let t = (e.y as usize).min(size.1);
                    let area =
                        [l, t, (e.width as usize).min(size.0 - l), (e.height as usize).min(size.1 - t)];
                    if area[2] > 0 && area[3] > 0 {
                        self.put(&mut w, &[area]);
                    }
                }
                self.windows.push(w);
            }
            X::ShmCompletion(e) => {
                let of = |w: &&mut Window| w.buffer.as_ref().is_some_and(|b| b.shared == Some(e.shmseg));
                if let Some(b) = self.windows.iter_mut().find(of).and_then(|w| w.buffer.as_mut()) {
                    b.busy = false;
                }
            }
            X::FocusIn(e) | X::FocusOut(e)
                if matches!(e.mode, NotifyMode::GRAB | NotifyMode::UNGRAB)
                    || matches!(e.detail, NotifyDetail::POINTER) => {}
            X::FocusIn(e) => {
                let id = self.find(e.event).map(|w| w.id);
                if id.is_some() && self.focus != id {
                    self.focus = id;
                    self.out.push(Event::Focus(id.unwrap(), true));
                }
            }
            X::FocusOut(e) => {
                let id = self.find(e.event).map(|w| w.id);
                if let Some(id) = self.focus.take_if(|f| Some(*f) == id) {
                    self.focus_method(None);
                    self.forget_partial();
                    self.out.push(Event::Focus(id, false));
                }
            }
            X::KeyPress(e) => {
                self.time = e.time;
                if !self.forward(&e) {
                    self.key(&e);
                }
            }
            X::KeyRelease(e) => {
                self.time = e.time;
                self.forward(&e);
                if let Some(id) =
                    self.focus.filter(|_| self.keys.as_ref().is_some_and(|k| k.is_control(e.detail as u32)))
                {
                    self.out.push(Event::ControlUp(id));
                }
            }
            X::MappingNotify(_) | X::XkbNewKeyboardNotify(_) | X::XkbMapNotify(_) => self.stale_keys = true,
            X::XinputButtonPress(e) => {
                self.forget_partial();
                self.time = e.time;
                self.button(&e, true);
            }
            X::XinputButtonRelease(e) => {
                self.time = e.time;
                self.button(&e, false);
            }
            X::XinputMotion(e) => {
                self.time = e.time;
                self.moved(&e);
            }
            X::XinputEnter(e) => {
                // Wheels may have turned elsewhere.
                self.find_wheels();
                if !self.is_dragging()
                    && let Some((id, p)) = self.point(e.event, (whole(e.event_x), whole(e.event_y)))
                {
                    self.out.push(Event::Moved(id, p, held(e.mods.effective as u16)));
                }
            }
            X::XinputLeave(e) => {
                let id = self.find(e.event).map(|w| w.id);
                if let Some(id) = id.filter(|_| e.mode == xinput::NotifyMode::NORMAL && self.held_button == 0)
                {
                    self.out.push(Event::Left(id));
                }
            }
            X::XinputDeviceChanged(_) | X::XinputHierarchy(_) => self.find_wheels(),
            X::ClientMessage(e) if e.format == 32 => self.message(e),
            X::Error(e) => {
                if std::env::var_os("REMEX_DEBUG").is_some() {
                    eprintln!("remex: {e:?}");
                }
                self.method_error(&e);
            }
            _ => {}
        }
    }

    fn message(&mut self, e: ClientMessageEvent) {
        let data = e.data.as_data32();
        if e.type_ != self.a.WM_PROTOCOLS {
            return self.drag_message(&e);
        }
        let Some(w) = self.windows.iter_mut().find(|w| w.x == e.window) else { return };
        if data[0] == self.a.WM_DELETE_WINDOW {
            self.out.push(Event::Close(w.id));
        } else if data[0] == self.a._NET_WM_PING {
            self.ask(self.root, self.a.WM_PROTOCOLS, data);
        } else if data[0] == self.a._NET_WM_SYNC_REQUEST {
            w.sync = Some(sync::Int64 { hi: data[3] as i32, lo: data[2] });
        }
    }

    fn read_scale(&mut self) {
        if let Ok(d) = new_from_default(&*self.c) {
            self.database = d;
        }
        let scale = scale_of(&self.database);
        if self.scale != scale {
            self.scale = scale;
            self.cursors = None;
            self.cursor_ids.clear();
            self.replace_all();
        }
    }

    fn read_supported(&mut self) {
        let get = self.c.get_property(false, self.root, self.a._NET_SUPPORTED, AtomEnum::ATOM, 0, 4096);
        if let Ok(Ok(p)) = get.map(|c| c.reply()) {
            self.supported = p.value32().map_or(vec![], |v| v.collect());
        }
        self.replace_all();
    }

    /// The same contents need other margins, or are drawn larger.
    fn replace_all(&mut self) {
        for n in 0..self.windows.len() {
            let (scale, shadow) = (self.scale, self.has_shadows());
            let w = &self.windows[n];
            let was = w.placement;
            let now = Placement { scale, shadow, ..was };
            if was.is_free() && was != now {
                let (width, height) = now.frame(true).size(now.pixels());
                let size = ConfigureWindowAux::new().width(width as u32).height(height as u32);
                let _ = self.c.configure_window(w.x, &size);
            }
            self.place(n);
        }
    }

    fn create(&mut self, id: WindowId, wanted: &Wanted) -> Any {
        let (c, a) = (self.c.clone(), self.a);
        let (x, gc, counter) = (c.generate_id()?, c.generate_id()?, c.generate_id()?);
        let placement = Placement {
            size: wanted.size,
            scale: self.scale,
            maximized: wanted.maximized,
            full_screen: wanted.full_screen,
            system_bar: wanted.system_bar,
            shadow: self.has_shadows(),
            ..Placement::default()
        };
        // A window that fills the screen gets its size from the window manager,
        // and this one afterwards.
        let free = Placement { maximized: false, full_screen: false, ..placement };
        let (width, height) = free.frame(true).size(free.pixels());
        let margin = free.margin().map(|m| (m * self.scale).round() as u32);
        let at = wanted.at.map(|(l, t)| {
            let px = |v: f64, m: u32| (v * self.scale as f64).round() as i32 - m as i32;
            (px(l, margin[0]), px(t, margin[1]))
        });
        let events = EventMask::EXPOSURE
            | EventMask::STRUCTURE_NOTIFY
            | EventMask::FOCUS_CHANGE
            | EventMask::PROPERTY_CHANGE
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE;
        let look = CreateWindowAux::new()
            .background_pixmap(NONE)
            .border_pixel(0)
            .bit_gravity(Gravity::NORTH_WEST)
            .colormap(self.colors)
            .event_mask(events);
        let (l, t) = at.unwrap_or((0, 0));
        let size = (width.min(32767) as u16, height.min(32767) as u16);
        let class = WindowClass::INPUT_OUTPUT;
        c.create_window(
            self.depth,
            x,
            self.root,
            l as i16,
            t as i16,
            size.0,
            size.1,
            0,
            class,
            self.visual,
            &look,
        )?;
        c.create_gc(gc, x, &CreateGCAux::new().graphics_exposures(0))?;
        let mask = xinput::XIEventMask::MOTION
            | xinput::XIEventMask::BUTTON_PRESS
            | xinput::XIEventMask::BUTTON_RELEASE
            | xinput::XIEventMask::ENTER
            | xinput::XIEventMask::LEAVE
            | xinput::XIEventMask::DEVICE_CHANGED;
        let mask = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] };
        xinput::xi_select_events(&*c, x, &[mask])?;

        let own = WmSizeHintsSpecification::UserSpecified;
        let least = |v: f32, m: u32, n: u32| (v * self.scale) as i32 + (m + n) as i32;
        let hints = WmSizeHints {
            position: at.map(|(l, t)| (own, l, t)),
            size: Some((WmSizeHintsSpecification::ProgramSpecified, size.0 as i32, size.1 as i32)),
            min_size: Some((least(320.0, margin[0], margin[2]), least(200.0, margin[1], margin[3]))),
            win_gravity: Some(Gravity::STATIC),
            ..WmSizeHints::new()
        };
        hints.set_normal_hints(&*c, x)?;
        WmHints { input: Some(true), initial_state: Some(WmHintsState::Normal), ..WmHints::new() }
            .set(&*c, x)?;
        let set8 =
            |p: Atom, kind: Atom, v: &[u8]| c.change_property8(PropMode::REPLACE, x, p, kind, v).map(drop);
        let set32 = |p: Atom, kind: AtomEnum, v: &[u32]| {
            c.change_property32(PropMode::REPLACE, x, p, kind, v).map(drop)
        };
        let string = u32::from(AtomEnum::STRING);
        set8(AtomEnum::WM_CLASS.into(), string, format!("{0}\0{0}\0", crate::APP_ID).as_bytes())?;
        set32(a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
        set8(a.WM_CLIENT_MACHINE, string, crate::host_name().as_bytes())?;
        set32(a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_NORMAL])?;
        sync::create_counter(&*c, counter, sync::Int64 { hi: 0, lo: 0 })?;
        set32(a._NET_WM_SYNC_REQUEST_COUNTER, AtomEnum::CARDINAL, &[counter])?;
        set32(a.WM_PROTOCOLS, AtomEnum::ATOM, &[a.WM_DELETE_WINDOW, a._NET_WM_PING, a._NET_WM_SYNC_REQUEST])?;
        set32(a.XdndAware, AtomEnum::ATOM, &[5])?;
        // Without borders, but all else that the window manager offers.
        let hints = [2, 0, !wanted.system_bar as u32 ^ 1, 0, 0];
        c.change_property32(PropMode::REPLACE, x, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &hints)?;
        let mut state = vec![];
        if wanted.maximized {
            state.extend([a._NET_WM_STATE_MAXIMIZED_HORZ, a._NET_WM_STATE_MAXIMIZED_VERT]);
        }
        if wanted.full_screen {
            state.push(a._NET_WM_STATE_FULLSCREEN);
        }
        set32(a._NET_WM_STATE, AtomEnum::ATOM, &state)?;
        if let Some(startup) = &wanted.startup {
            set8(a._NET_STARTUP_ID, a.UTF8_STRING, startup.as_bytes())?;
        } else if self.time != CURRENT_TIME {
            set32(a._NET_WM_USER_TIME, AtomEnum::CARDINAL, &[self.time])?;
        }
        let cursor = self.cursor(self.shape);
        c.change_window_attributes(x, &ChangeWindowAttributesAux::new().cursor(cursor))?;
        self.windows.push(Window {
            id,
            x,
            gc,
            size,
            placement,
            counter,
            sync: None,
            buffer: None,
            due: None,
            told: None,
            seen: true,
            margin: None,
        });
        self.place(self.windows.len() - 1);
        c.map_window(x)?;
        if let Some(startup) = &wanted.startup {
            // Ends the busy cursor.
            let id = startup.replace('\\', "\\\\").replace('"', "\\\"");
            let text = format!("remove: ID=\"{id}\"\0");
            for (n, part) in text.as_bytes().chunks(20).enumerate() {
                let mut data = [0; 20];
                data[..part.len()].copy_from_slice(part);
                let kind = if n == 0 { self.a._NET_STARTUP_INFO_BEGIN } else { self.a._NET_STARTUP_INFO };
                let message = ClientMessageEvent::new(8, x, kind, data);
                c.send_event(false, self.root, EventMask::PROPERTY_CHANGE, message)?;
            }
        }
        c.flush()?;
        Ok(())
    }
}

impl Display for X11 {
    fn fd(&self) -> RawFd {
        self.c.stream().as_raw_fd()
    }

    fn due(&mut self) -> Option<Instant> {
        // Answers that were waited for may have brought events with them.
        while let Ok(Some(e)) = self.c.poll_for_event() {
            self.pending.push_back(e);
        }
        if !self.pending.is_empty() || !self.out.is_empty() {
            return Some(Instant::now());
        }
        let ready = |w: &&Window| w.buffer.as_ref().is_none_or(|b| !b.busy);
        self.windows.iter().filter(ready).filter_map(|w| w.due).min()
    }

    fn events(&mut self) -> Vec<Event> {
        if !self.warm && self.windows.iter().any(|w| w.buffer.is_some()) {
            self.warm_up();
        }
        loop {
            let next = match self.pending.pop_front() {
                Some(e) => Ok(Some(e)),
                None => self.c.poll_for_event(),
            };
            match next {
                Ok(Some(e)) => self.event(e),
                Ok(None) => break,
                Err(_) => {
                    if !std::mem::replace(&mut self.gone, true) {
                        self.out.push(Event::Gone);
                    }
                    break;
                }
            }
        }
        let now = Instant::now();
        for w in &mut self.windows {
            if w.buffer.as_ref().is_none_or(|b| !b.busy) && w.due.take_if(|d| *d <= now).is_some() {
                self.out.push(Event::Frame(w.id));
            }
        }
        std::mem::take(&mut self.out)
    }

    fn flush(&mut self) {
        let _ = self.c.flush();
    }

    fn open(&mut self, id: WindowId, wanted: &Wanted) {
        if let Err(e) = self.create(id, wanted) {
            eprintln!("remex: {e}");
        }
    }

    fn close(&mut self, id: WindowId) {
        let Some(n) = self.windows.iter().position(|w| w.id == id) else { return };
        let w = self.windows.remove(n);
        let _ = self.c.free_gc(w.gc);
        let _ = sync::destroy_counter(&*self.c, w.counter);
        self.leave_method(w.x);
        let _ = self.c.destroy_window(w.x);
        if let Some(b) = w.buffer {
            self.free(b);
        }
        self.focus.take_if(|f| *f == id);
        if self.is_dragging() && self.drag.as_ref().is_some_and(|d| d.from == id) {
            // Nobody tells when the button is let go anymore.
            self.end_drag();
            self.out.push(Event::DragEnded(None, None));
        }
        self.incoming.take_if(|i| i.window == id);
        let _ = self.c.flush();
    }

    fn present(&mut self, id: WindowId, raster: &mut Raster, scene: &Scene, focused: bool) -> bool {
        let Some(n) = self.windows.iter().position(|w| w.id == id && w.told.is_some()) else { return false };
        let mut w = self.windows.swap_remove(n);
        let shown = self.draw(&mut w, raster, scene, focused);
        if let Some(value) = w.sync.take() {
            let _ = sync::set_counter(&*self.c, w.counter, value);
        }
        self.windows.push(w);
        let _ = self.c.flush();
        shown
    }

    fn rest(&mut self) {}

    fn set_title(&mut self, id: WindowId, title: &str) {
        let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
        let (name, kind) = (self.a._NET_WM_NAME, self.a.UTF8_STRING);
        let _ = self.c.change_property8(PropMode::REPLACE, w.x, name, kind, title.as_bytes());
        // For old programs, which only know this one.
        let _ = self.c.change_property8(PropMode::REPLACE, w.x, AtomEnum::WM_NAME, kind, title.as_bytes());
    }

    fn set_cursor(&mut self, shape: Shape) {
        if self.shape != shape {
            self.shape = shape;
            let cursor = self.cursor(shape);
            for w in &self.windows {
                let look = ChangeWindowAttributesAux::new().cursor(cursor);
                let _ = self.c.change_window_attributes(w.x, &look);
            }
        }
    }

    fn start_move(&mut self, id: WindowId) {
        self.move_resize(id, 8);
    }

    fn start_resize(&mut self, id: WindowId, edge: Edge) {
        let direction = match edge {
            Edge::TopLeft => 0,
            Edge::Top => 1,
            Edge::TopRight => 2,
            Edge::Right => 3,
            Edge::BottomRight => 4,
            Edge::Bottom => 5,
            Edge::BottomLeft => 6,
            Edge::Left => 7,
        };
        self.move_resize(id, direction);
    }

    fn show_window_menu(&mut self, id: WindowId, _at: Point) {
        let Some(x) = self.window(id).map(|w| w.x) else { return };
        if self.can(self.a._GTK_SHOW_WINDOW_MENU) {
            self.let_go();
            let (l, t) = self.root_at;
            self.ask(x, self.a._GTK_SHOW_WINDOW_MENU, [2, l as u32, t as u32, 0, 0]);
        }
    }

    fn minimize(&mut self, id: WindowId) {
        if let Some(x) = self.window(id).map(|w| w.x) {
            self.ask(x, self.a.WM_CHANGE_STATE, [3, 0, 0, 0, 0]);
        }
    }

    fn set_maximized(&mut self, id: WindowId, on: bool) {
        self.set_state(id, on, self.a._NET_WM_STATE_MAXIMIZED_HORZ, self.a._NET_WM_STATE_MAXIMIZED_VERT);
    }

    fn set_full_screen(&mut self, id: WindowId, on: bool) {
        self.set_state(id, on, self.a._NET_WM_STATE_FULLSCREEN, 0);
    }

    fn activate(&mut self, id: WindowId, token: Option<&str>) {
        let Some(x) = self.window(id).map(|w| w.x) else { return };
        // The end of the token is the time when the user did something.
        let time = token.and_then(|t| t.rsplit_once("_TIME")?.1.parse().ok()).unwrap_or(self.time);
        if self.can(self.a._NET_ACTIVE_WINDOW) {
            self.ask(x, self.a._NET_ACTIVE_WINDOW, [1, time, 0, 0, 0]);
        } else {
            let _ = self.c.configure_window(x, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
            let _ = self.c.set_input_focus(InputFocus::PARENT, x, time);
            let _ = self.c.flush();
        }
    }

    fn activation_token(&mut self, _id: WindowId) -> Option<String> {
        // Others only look at the time.
        Some(format!("remex-{}_TIME{}", std::process::id(), self.time))
    }

    fn handle(&mut self, id: WindowId) -> String {
        self.window(id).map_or(String::new(), |w| format!("x11:{:x}", w.x))
    }

    fn text(&mut self, board: Board) -> Option<String> {
        self.read_board(board)
    }

    fn set_text(&mut self, board: Board, text: &str) {
        self.own_board(board, text);
    }

    fn start_drag(&mut self, id: WindowId, what: Dragged, raster: &mut Raster, icon: &Scene, size: Point) {
        if self.held_button != 0 {
            self.begin_drag(id, what, raster, icon, size);
        }
    }

    fn show_dragged(&mut self, on: bool) {
        let Some(d) = &self.drag else { return };
        let _ = if on { self.c.map_window(d.icon) } else { self.c.unmap_window(d.icon) };
        let _ = self.c.flush();
    }

    fn cancel_drag(&mut self) {
        self.leave_target();
        self.end_drag();
        let _ = self.c.flush();
    }

    fn set_caret(&mut self, id: WindowId, caret: Option<Rect>) {
        if self.focus == Some(id) && self.warm {
            self.place_method(id, caret);
        }
    }

    fn reset_input(&mut self, _id: WindowId) {
        self.restart_method();
    }

    fn finish(&mut self) {
        self.save_boards();
    }
}

impl X11 {
    fn forget_partial(&mut self) {
        if let Some(k) = &mut self.keys {
            k.forget_partial();
        }
    }

    /// Shows a scene. Returns whether there will be another frame event.
    fn draw(&mut self, w: &mut Window, raster: &mut Raster, scene: &Scene, focused: bool) -> bool {
        let (px, frame) = (w.placement.pixels(), w.placement.frame(focused));
        // Rounding must not leave the last pixels of the window empty.
        let all = (w.size.0 as usize, w.size.1 as usize);
        let [l, t, ..] = frame.margin;
        let px = (px.0.min(all.0 - l.min(all.0 - 1)), px.1.min(all.1 - t.min(all.1 - 1)));
        let rest = (all.0.saturating_sub(l + px.0), all.1.saturating_sub(t + px.1));
        let (px, margin) = match w.placement.margin()[2] {
            0.0 => ((px.0 + rest.0, px.1 + rest.1), frame.margin),
            _ => (px, [l, t, rest.0, rest.1]),
        };
        let frame = Frame { margin, ..frame };
        let size = frame.size(px);
        if w.buffer.as_ref().is_some_and(|b| b.busy) {
            w.due = Some(Instant::now());
            return true;
        }
        match &mut w.buffer {
            Some(b) if b.memory.len() >= size.0 * size.1 && b.memory.len() < size.0 * size.1 * 3 => {
                b.size = size
            }
            b => {
                if let Some(b) = b.take() {
                    self.free(b);
                }
                w.buffer = self.new_buffer(size);
            }
        }
        let Some(b) = &mut w.buffer else { return false };
        let areas = raster.plan(scene, px, frame, &b.shown);
        if areas.is_empty() {
            return false;
        }
        raster.draw(scene, Canvas { pixels: b.memory.pixels(), stride: size.0 }, &mut b.shown);
        self.put(w, &areas);
        w.due = Some(Instant::now() + self.interval);
        true
    }

    /// Ends the grab of the button that is held, as the window manager needs
    /// the mouse.
    fn let_go(&mut self) {
        self.held_button = 0;
        let Ok(Ok(all)) = xinput::xi_query_device(&*self.c, 1u16).map(|c| c.reply()) else { return };
        for d in all.infos.iter().filter(|d| d.type_ == xinput::DeviceType::MASTER_POINTER) {
            let _ = xinput::xi_ungrab_device(&*self.c, CURRENT_TIME, d.deviceid);
        }
        let _ = self.c.ungrab_pointer(CURRENT_TIME);
    }

    fn move_resize(&mut self, id: WindowId, direction: u32) {
        let Some(x) = self.window(id).map(|w| w.x) else { return };
        if self.can(self.a._NET_WM_MOVERESIZE) {
            self.let_go();
            let (l, t) = self.pressed_at;
            self.ask(x, self.a._NET_WM_MOVERESIZE, [l as u32, t as u32, direction, 1, 1]);
        }
    }
}
