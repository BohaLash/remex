//! Dragging of files and tabs, within the application and to and from others.

use super::X11;
use crate::display::{Dragged, Event, Point, dropped};
use remex_editor::WindowId;
use remex_raster::{Canvas, Frame, Raster};
use remex_ui::Scene;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, *};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

/// What another application drags above one of our windows.
pub struct Incoming {
    pub window: WindowId,
    from: Window,
    kind: Option<Atom>,
    at: Point,
}

/// What we drag.
pub struct Drag {
    pub from: WindowId,
    what: Dragged,
    /// A small window at the mouse.
    pub icon: Window,
    pixels: Pixmap,
    /// The window of another application below the mouse.
    over: Option<Window>,
    accepted: bool,
    own: Option<(WindowId, Point)>,
    /// It was let go, and the other application takes it. That may never end.
    pub dropped: bool,
}

/// From the mouse to the small window, which must not be in the way.
const AWAY: i32 = 12;

impl X11 {
    fn tell(&self, to: Window, kind: Atom, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, to, kind, data);
        let _ = self.c.send_event(false, to, EventMask::NO_EVENT, message);
        let _ = self.c.flush();
    }

    /// Messages between who drags something and who it is dragged to.
    pub(super) fn drag_message(&mut self, e: &ClientMessageEvent) {
        let (a, data) = (self.a, e.data.as_data32());
        if e.type_ == a.XdndEnter {
            let Some(window) = self.find(e.window).map(|w| w.id) else { return };
            let mut types = data[2..5].to_vec();
            if data[1] & 1 != 0 {
                let get = self.c.get_property(false, data[0], a.XdndTypeList, AtomEnum::ATOM, 0, 1024);
                let all = get.ok().and_then(|c| c.reply().ok());
                types = all.and_then(|p| Some(p.value32()?.collect())).unwrap_or_default();
            }
            let good = [a.URI_LIST, a.UTF8_STRING, a.TEXT_PLAIN_UTF8, a.TEXT_PLAIN, AtomEnum::STRING.into()];
            let kind = good.into_iter().find(|g| types.contains(g));
            self.incoming = Some(Incoming { window, from: data[0], kind, at: (0.0, 0.0) });
        } else if e.type_ == a.XdndPosition {
            let (x, y) = ((data[2] >> 16) as i16, data[2] as i16);
            let corner = self.c.translate_coordinates(self.root, e.window, x, y).ok();
            let corner = corner.and_then(|c| c.reply().ok());
            let at = corner.and_then(|c| self.point(e.window, (c.dst_x as f64, c.dst_y as f64)));
            let Some(i) = self.incoming.as_mut().filter(|i| i.from == data[0]) else { return };
            i.at = at.map_or(i.at, |a| a.1);
            let ok = i.kind.is_some();
            let action = if ok { a.XdndActionCopy } else { NONE };
            // Every move is of interest, thus no area.
            self.tell(data[0], a.XdndStatus, [e.window, 2 | ok as u32, 0, 0, action]);
        } else if e.type_ == a.XdndLeave {
            self.incoming = None;
        } else if e.type_ == a.XdndDrop {
            let Some(i) = self.incoming.take() else { return };
            let time = if data[2] == 0 { CURRENT_TIME } else { data[2] };
            let bytes = i.kind.and_then(|k| self.fetch(a.XdndSelection, k, time));
            let ok = bytes.is_some();
            if let Some(b) = bytes {
                let (files, text) = dropped(&b, i.kind == Some(a.URI_LIST));
                self.out.push(Event::Dropped(i.window, i.at, files, text));
            }
            let action = if ok { a.XdndActionCopy } else { NONE };
            self.tell(i.from, a.XdndFinished, [e.window, ok as u32, action, 0, 0]);
        } else if e.type_ == a.XdndStatus {
            if let Some(d) = self.drag.as_mut().filter(|d| d.over == Some(data[0])) {
                d.accepted = data[1] & 1 != 0;
            }
        } else if e.type_ == a.XdndFinished
            && self.drag.as_ref().is_some_and(|d| d.dropped && d.over == Some(data[0]))
        {
            self.end_drag();
        }
    }

    pub(super) fn drag_content(&self, selection: Atom, target: Atom) -> Option<(Atom, Vec<u8>)> {
        let Some(Drag { what: Dragged::File(f), .. }) = &self.drag else { return None };
        let a = &self.a;
        if selection != a.XdndSelection {
            return None;
        }
        if target == a.URI_LIST {
            return Some((target, (remex_config::file_url(f) + "\r\n").into_bytes()));
        }
        let texts = [a.UTF8_STRING, a.TEXT_PLAIN_UTF8, a.TEXT_PLAIN];
        texts.contains(&target).then(|| (target, f.to_string_lossy().into_owned().into_bytes()))
    }

    pub(super) fn begin_drag(
        &mut self,
        id: WindowId,
        what: Dragged,
        r: &mut Raster,
        icon: &Scene,
        size: Point,
    ) {
        self.end_drag();
        let scale = self.scale;
        let px = ((size.0 * scale).ceil() as usize, (size.1 * scale).ceil() as usize);
        let ids = (self.c.generate_id(), self.c.generate_id(), self.c.generate_id());
        let (Ok(window), Ok(pixels), Ok(gc)) = ids else { return };
        let Some(mut b) = self.new_buffer(px) else { return };
        let frame = Frame { scale, ..Frame::default() };
        r.plan(icon, px, frame, &b.shown);
        r.draw(icon, Canvas { pixels: b.memory.pixels(), stride: px.0 }, &mut b.shown);
        let (w, h) = (px.0 as u16, px.1 as u16);
        let _ = self.c.create_pixmap(self.depth, pixels, self.root, w, h);
        let _ = self.c.create_gc(gc, pixels, &CreateGCAux::new());
        let rows = (200_000 / (px.0 * 4)).max(1);
        for (n, part) in b.memory.pixels()[..px.0 * px.1].chunks(px.0 * rows).enumerate() {
            let bytes: Vec<u8> = part.iter().flat_map(|p| p.to_le_bytes()).collect();
            let (top, high) = ((n * rows) as i16, (part.len() / px.0) as u16);
            let _ =
                self.c.put_image(ImageFormat::Z_PIXMAP, pixels, gc, w, high, 0, top, 0, self.depth, &bytes);
        }
        let _ = self.c.free_gc(gc);
        self.free(b);
        let look = CreateWindowAux::new()
            .background_pixmap(pixels)
            .border_pixel(0)
            .override_redirect(1)
            .colormap(self.colors);
        let (l, t) = (self.root_at.0 as i32 + AWAY, self.root_at.1 as i32 + AWAY);
        let class = WindowClass::INPUT_OUTPUT;
        let _ = self.c.create_window(
            self.depth,
            window,
            self.root,
            l as i16,
            t as i16,
            w,
            h,
            0,
            class,
            self.visual,
            &look,
        );
        let kind = [self.a._NET_WM_WINDOW_TYPE_DND];
        let property = self.a._NET_WM_WINDOW_TYPE;
        let _ = self.c.change_property32(PropMode::REPLACE, window, property, AtomEnum::ATOM, &kind);
        let _ = self.c.map_window(window);
        if let Dragged::File(_) = what {
            let _ = self.c.set_selection_owner(self.boards.window, self.a.XdndSelection, self.time);
        }
        self.drag = Some(Drag {
            from: id,
            what,
            icon: window,
            pixels,
            over: None,
            accepted: false,
            own: None,
            dropped: false,
        });
        self.drag_to(self.root_at);
    }

    /// Finds the window at a place that knows about dragging.
    fn window_at(&self, (x, y): (i16, i16)) -> Option<Window> {
        let mut at = self.root;
        for _ in 0..10 {
            let r = self.c.translate_coordinates(self.root, at, x, y).ok()?.reply().ok()?;
            if r.child == NONE {
                return None;
            }
            at = r.child;
            let aware =
                self.c.get_property(false, at, self.a.XdndAware, AtomEnum::ATOM, 0, 1).ok()?.reply().ok()?;
            if aware.value_len > 0 {
                return Some(at);
            }
        }
        None
    }

    pub(super) fn drag_to(&mut self, at: (i16, i16)) {
        let below = self.window_at(at);
        let own = below.and_then(|x| {
            let r = self.c.translate_coordinates(self.root, x, at.0, at.1).ok()?.reply().ok()?;
            self.point(x, (r.dst_x as f64, r.dst_y as f64))
        });
        let (a, from, time) = (self.a, self.boards.window, self.time);
        let Some(d) = &mut self.drag else { return };
        if d.dropped {
            return;
        }
        let place = ConfigureWindowAux::new()
            .x(at.0 as i32 + AWAY)
            .y(at.1 as i32 + AWAY)
            .stack_mode(StackMode::ABOVE);
        let _ = self.c.configure_window(d.icon, &place);
        if d.what == Dragged::Tab {
            d.own = own;
            self.out.push(Event::DraggedOver(own));
        } else {
            // Files go to our own windows in the same way as to others.
            let was = d.over;
            if was != below {
                (d.over, d.accepted) = (below, false);
                if let Some(w) = was {
                    self.tell(w, a.XdndLeave, [from, 0, 0, 0, 0]);
                }
                if let Some(w) = below {
                    let types = [a.URI_LIST, a.UTF8_STRING, a.TEXT_PLAIN];
                    self.tell(w, a.XdndEnter, [from, 5 << 24, types[0], types[1], types[2]]);
                }
            }
            if let Some(w) = below {
                let place = (at.0 as u16 as u32) << 16 | at.1 as u16 as u32;
                self.tell(w, a.XdndPosition, [from, 0, place, time, a.XdndActionCopy]);
            }
        }
        let _ = self.c.flush();
    }

    /// The button was let go.
    pub(super) fn drop_dragged(&mut self) {
        let (at, scale) = (self.root_at, self.scale as f64);
        let Some(d) = &mut self.drag else { return };
        if d.what == Dragged::Tab {
            let (own, screen) = (d.own, (at.0 as f64 / scale, at.1 as f64 / scale));
            self.end_drag();
            self.out.push(Event::DragEnded(own, Some(screen)));
            return;
        }
        let (over, accepted) = (d.over, d.accepted);
        d.dropped = accepted;
        let _ = self.c.unmap_window(d.icon);
        let (a, from, time) = (self.a, self.boards.window, self.time);
        match over {
            Some(w) if accepted => self.tell(w, a.XdndDrop, [from, 0, time, 0, 0]),
            Some(w) => self.tell(w, a.XdndLeave, [from, 0, 0, 0, 0]),
            None => {}
        }
        if !accepted {
            self.end_drag();
        }
        self.out.push(Event::DragEnded(None, None));
    }

    /// Tells the window below the mouse that nothing will be dropped there.
    pub(super) fn leave_target(&self) {
        if let Some(Drag { over: Some(w), dropped: false, .. }) = self.drag {
            self.tell(w, self.a.XdndLeave, [self.boards.window, 0, 0, 0, 0]);
        }
    }

    pub(super) fn end_drag(&mut self) {
        if let Some(d) = self.drag.take() {
            let _ = self.c.destroy_window(d.icon);
            let _ = self.c.free_pixmap(d.pixels);
        }
    }
}
