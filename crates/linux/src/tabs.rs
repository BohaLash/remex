//! Tabs that are dragged from one window to another, or to a new one.
//!
//! Above the tabs of a window the tab is one of them. Elsewhere a picture of it
//! follows the mouse, and a new window opens where it is let go.

use crate::display::{Dragged, Point};
use crate::shell::Shell;
use remex_editor::window::Group;
use remex_editor::{ViewId, WindowId};
use remex_ui::Rect;

pub struct TabDrag {
    view: ViewId,
    /// Where the mouse holds the tab, from its corner.
    grab: (f32, f32),
    /// The window whose tabs it is among now.
    inside: Option<WindowId>,
    /// Where it was at first.
    from: WindowId,
    place: (usize, usize),
}

impl Shell {
    /// The tab was pulled away from all others.
    pub fn tear_off(&mut self, id: WindowId) {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        let Some(d) = w.ui.dragged_tab() else { return };
        let place = w.ui.tab_place(d.view).unwrap_or(Rect::new(0.0, 0.0, 120.0, 28.0));
        let (icon, size) = (w.ui.picture_of(place), (place.w, place.h));
        w.ui.release_tab();
        let groups = self.app.window(id).map_or(&[][..], |w| &w.groups).iter().enumerate();
        let of = |(g, group): (usize, &Group)| Some((g, group.tabs.iter().position(|t| *t == d.view)?));
        let place = groups.filter_map(of).next().unwrap_or_default();
        self.tab_drag = Some(TabDrag { view: d.view, grab: d.grab, inside: None, from: id, place });
        self.app.redraw = true;
        self.display.borrow_mut().start_drag(id, Dragged::Tab, &mut self.raster, &icon, size);
    }

    pub fn tab_over(&mut self, over: Option<(WindowId, Point)>) {
        let Some(d) = &mut self.tab_drag else { return };
        if !self.app.views.contains_key(&d.view) {
            self.tab_drag = None;
            return;
        }
        let app = &mut self.app;
        if let Some(id) = d.inside
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == id)
        {
            let at = over.filter(|o| o.0 == id).map(|o| o.1);
            if let Some(at) = at {
                w.ui.mouse_move(app, at);
            }
            if at.is_some_and(|at| !w.ui.is_tab_out(at)) {
                return;
            }
            w.ui.release_tab();
            d.inside = None;
            app.redraw = true;
            self.display.borrow_mut().show_dragged(true);
        }
        if let Some((id, at)) = over
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == id)
            && w.ui.accepts_tab(at)
        {
            w.ui.take_tab(app, d.view, d.grab, at);
            d.inside = Some(id);
            self.display.borrow_mut().show_dragged(false);
        }
    }

    /// Puts the tab back to where it was.
    pub fn cancel_tab(&mut self) {
        self.display.borrow_mut().cancel_drag();
        let Some(d) = self.tab_drag.take() else { return };
        self.windows.iter_mut().filter(|w| w.ui.dragged_tab().is_some()).for_each(|w| w.ui.release_tab());
        let (group, index) = d.place;
        self.app.move_tab(d.view, d.from, group, index);
        self.app.redraw = true;
    }

    /// The tab was let go, maybe at a place on the screen.
    pub fn tab_dropped(&mut self, over: Option<(WindowId, Point)>, screen: Option<(f64, f64)>) {
        self.tab_over(over);
        let Some(d) = self.tab_drag.take() else { return };
        self.windows.iter_mut().filter(|w| w.ui.dragged_tab().is_some()).for_each(|w| w.ui.release_tab());
        self.app.redraw = true;
        let from = self.app.window_of(d.view);
        if d.inside.is_some() {
            self.app.active_window = from.or(self.app.active_window);
        } else if let Some(from) = from
            && !self.app.window(from).is_some_and(|w| w.has_only_a_tab())
            && let Some(w) = self.windows.iter().find(|w| w.id == from)
        {
            let size = (w.placement.size.0 as f64, w.placement.size.1 as f64);
            let first = w.ui.first_tab() as f64;
            let corner = |s: (f64, f64)| (s.0 - first - d.grab.0 as f64, s.1 - d.grab.1 as f64);
            let (x, y) = screen.map_or((-1e6, -1e6), corner);
            self.app.move_tab_to_new_window(d.view, Some([x, y.max(-1e6), size.0, size.1]));
        }
        // A window that had nothing else has no use anymore.
        let is_empty =
            |w: &remex_editor::window::Window| w.tabs().next().is_none() && w.side_bar.folders.is_empty();
        if self.app.windows.len() > 1 && self.app.window(d.from).is_some_and(is_empty) {
            self.app.discard_window(d.from);
        }
    }
}
