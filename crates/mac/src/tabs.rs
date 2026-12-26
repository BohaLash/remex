//! Tabs that are dragged from one window to another, or to a new one.
//!
//! The view where the mouse was pressed gets all events until the mouse is
//! released, wherever the tab is by then. So that view and its window stay
//! until the end, even if the window has lost its last tab.

use crate::shell::{self, Shell};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
use objc2_foundation::{NSPoint, NSRect};
use remex_editor::{ViewId, WindowId};

pub struct TabDrag {
    view: ViewId,
    /// Where the mouse holds the tab, from its corner.
    grab: (f32, f32),
    /// The window whose tabs it is among, unless it has one to itself now.
    inside: Option<WindowId>,
    /// The window that follows the mouse while the tab is not in another. It
    /// is invisible when it is not needed.
    own: Option<WindowId>,
    /// Where the mouse is in that window, from its top left corner.
    offset: (f64, f64),
}

/// What is left to do once the state is free, as AppKit calls back.
enum Step {
    Nothing,
    /// The window goes to a place, given for its top left corner.
    Follow(Retained<NSWindow>, NSPoint),
    /// The tab went to the second window.
    Join(Option<Retained<NSWindow>>, Retained<NSWindow>),
}

/// The place of an event on the screen. Windows may have moved since.
fn on_screen(e: &NSEvent) -> NSPoint {
    let height = MainThreadMarker::new()
        .and_then(|mtm| NSScreen::screens(mtm).firstObject())
        .map(|s| s.frame().size.height);
    match (e.CGEvent(), height) {
        (Some(c), Some(h)) => {
            let p = objc2_core_graphics::CGEvent::location(Some(&c));
            NSPoint::new(p.x, h - p.y)
        }
        _ => NSEvent::mouseLocation(),
    }
}

/// Takes part in a press on a tab.
pub fn pressed(window: WindowId) {
    shell::with(|s| {
        let tab = s.window(window).and_then(|w| w.ui.dragged_tab());
        s.tab_drag = tab.map(|d| TabDrag {
            view: d.view,
            grab: d.grab,
            inside: Some(window),
            own: None,
            offset: (0.0, 0.0),
        });
    });
}

/// Returns whether a tab was dragged.
pub fn dragged(e: &NSEvent) -> bool {
    let at = on_screen(e);
    let below = shell::with(|s| s.own_window()).flatten().and_then(|w| window_below(at, &w));
    match shell::with(|s| s.drag_tab(at, below)).flatten() {
        None => return false,
        Some(Step::Nothing) => {}
        Some(Step::Follow(w, corner)) => {
            w.setFrameTopLeftPoint(corner);
            if w.alphaValue() < 1.0 {
                w.setAlphaValue(1.0);
                w.setIgnoresMouseEvents(false);
                w.makeKeyAndOrderFront(None);
            }
        }
        Some(Step::Join(own, target)) => {
            if let Some(w) = own {
                w.setAlphaValue(0.0);
                w.setIgnoresMouseEvents(true);
            }
            target.makeKeyAndOrderFront(None);
        }
    }
    true
}

/// Returns whether a tab was dragged until now.
pub fn released(e: &NSEvent) -> bool {
    dragged(e) && shell::with(Shell::drop_tab).is_some()
}

/// The number of the window in front at a place, of any app, but not `w`.
fn window_below(at: NSPoint, w: &NSWindow) -> Option<isize> {
    let mtm = MainThreadMarker::new()?;
    Some(NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(at, w.windowNumber(), mtm))
}

fn contains(r: NSRect, p: NSPoint) -> bool {
    (r.origin.x..r.origin.x + r.size.width).contains(&p.x)
        && (r.origin.y..r.origin.y + r.size.height).contains(&p.y)
}

impl Shell {
    fn own_window(&mut self) -> Option<Retained<NSWindow>> {
        let own = self.tab_drag.as_ref()?.own?;
        self.window(own).map(|w| w.ns.clone())
    }

    /// A place on the screen in the coordinates of a window.
    fn place_in(&mut self, id: WindowId, at: NSPoint) -> Option<(f32, f32)> {
        let f = self.window(id)?.ns.frame();
        Some(((at.x - f.origin.x) as f32, (f.origin.y + f.size.height - at.y) as f32))
    }

    fn drag_tab(&mut self, at: NSPoint, below: Option<isize>) -> Option<Step> {
        let d = self.tab_drag.as_ref()?;
        let (view, own) = (d.view, d.own);
        if !self.app.views.contains_key(&view) {
            self.tab_drag = None;
            return None;
        }
        match d.inside {
            Some(id) => {
                let place = self.place_in(id, at)?;
                let i = self.windows.iter().position(|w| w.id == id)?;
                let ui = &mut self.windows[i].ui;
                ui.mouse_move(&mut self.app, place);
                if let (Some(now), Some(d)) = (ui.dragged_tab(), &mut self.tab_drag) {
                    d.grab = now.grab;
                }
                Some(if ui.is_tab_out(place) { self.tear_off(id, at) } else { Step::Nothing })
            }
            None => {
                let target = self.windows.iter().find(|w| {
                    Some(w.id) != own && Some(w.ns.windowNumber()) == below && contains(w.ns.frame(), at)
                });
                let target = target.map(|w| w.id);
                if let Some(id) = target
                    && let Some(place) = self.place_in(id, at)
                    && self.window(id).is_some_and(|w| w.ui.accepts_tab(place))
                {
                    return self.join(id, place);
                }
                Some(self.follow(at))
            }
        }
    }

    /// Moves the window of the tab, once there is one.
    fn follow(&mut self, at: NSPoint) -> Step {
        let Some(TabDrag { offset, .. }) = self.tab_drag else { return Step::Nothing };
        let corner = NSPoint::new(at.x - offset.0, at.y + offset.1);
        self.own_window().map_or(Step::Nothing, |w| Step::Follow(w, corner))
    }

    fn tear_off(&mut self, from: WindowId, at: NSPoint) -> Step {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == from) else { return Step::Nothing };
        w.ui.release_tab();
        let (mut first, buttons, frame) = (w.ui.first_tab(), w.ui.title_bar.1, w.ns.frame());
        let Some(TabDrag { view, grab, own, .. }) = self.tab_drag else { return Step::Nothing };
        let alone = self.app.window(from).is_some_and(|w| w.has_only_a_tab());
        let full = self.app.window(from).is_some_and(|w| w.full_screen);
        let own = match own {
            Some(own) => {
                self.app.move_tab(view, own, 0, 0);
                own
            }
            // A window with nothing else moves itself.
            None if alone && !full => from,
            None => {
                first = if buttons > 0.0 { w.ui.after_buttons(&self.app) } else { 80.0 };
                let (left, top) = (at.x - f64::from(first + grab.0), at.y + f64::from(grab.1));
                let size = if full { (1000.0, 700.0) } else { (frame.size.width, frame.size.height) };
                self.app.move_tab_to_new_window(view, Some([left, top - size.1, size.0, size.1]))
            }
        };
        if let Some(d) = &mut self.tab_drag {
            if d.own.is_none() {
                d.offset = (f64::from(first + grab.0), f64::from(grab.1));
            }
            (d.own, d.inside) = (Some(own), None);
        }
        self.app.redraw = true;
        self.follow(at)
    }

    fn join(&mut self, id: WindowId, place: (f32, f32)) -> Option<Step> {
        let own = self.own_window();
        let d = self.tab_drag.as_mut()?;
        d.inside = Some(id);
        let (view, grab) = (d.view, d.grab);
        let w = self.windows.iter_mut().find(|w| w.id == id)?;
        w.ui.take_tab(&mut self.app, view, grab, place);
        Some(Step::Join(own, w.ns.clone()))
    }

    /// The tab stays where it is now.
    fn drop_tab(&mut self) {
        let Some(d) = self.tab_drag.take() else { return };
        for w in &mut self.windows {
            if w.ui.dragged_tab().is_some() {
                w.ui.release_tab();
            }
        }
        if let Some(own) = d.own
            && self.app.window(own).is_some_and(|w| w.tabs().next().is_none())
        {
            self.app.discard_window(own);
        }
        self.app.active_window = self.app.window_of(d.view).or(self.app.active_window);
        self.app.redraw = true;
    }
}
