//! What the application needs of a display server, which is either Wayland or
//! X11.

use remex_editor::WindowId;
use remex_editor::context::KeyPress;
use remex_raster::{Frame, Raster};
use remex_ui::{Button, Rect, Scene};
use std::ops::Range;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::Instant;

/// A place in a window, in points from the corner of its contents.
pub type Point = (f32, f32);

/// How a window is on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placement {
    /// In points, without the shadow.
    pub size: (f32, f32),
    pub scale: f32,
    pub maximized: bool,
    pub full_screen: bool,
    /// Next to others, or at an edge of the screen.
    pub tiled: bool,
    /// Which edges can be dragged all the same: left, top, right and bottom.
    pub loose: [bool; 4],
    /// The desktop has no use for these buttons.
    pub no_minimize: bool,
    pub no_maximize: bool,
    /// The system draws the title bar.
    pub system_bar: bool,
    /// The desktop shows what is transparent, such as shadows.
    pub shadow: bool,
}

/// Points around a window for its shadow: left, top, right and bottom.
pub const SHADOW: [f32; 4] = [24.0, 18.0, 24.0, 30.0];
const RADIUS: f32 = 10.0;

impl Placement {
    /// Can the edges be dragged?
    pub fn is_free(&self) -> bool {
        !self.maximized && !self.full_screen && !self.tiled && !self.system_bar
    }

    /// Which edges can be dragged: left, top, right and bottom.
    pub fn edges(&self) -> [bool; 4] {
        let is_tiled = self.tiled && !self.maximized && !self.full_screen && !self.system_bar;
        if is_tiled { self.loose } else { [self.is_free(); 4] }
    }

    /// Room around the contents in points.
    pub fn margin(&self) -> [f32; 4] {
        match (self.is_free(), self.shadow) {
            (true, true) => SHADOW,
            // Only a line, as other windows may have the same color.
            (true, false) => [1.0 / self.scale; 4],
            _ => [0.0; 4],
        }
    }

    pub fn frame(&self, focused: bool) -> Frame {
        let soft = self.is_free() && self.shadow;
        let ([l, t, r, b], (w, h)) = (self.margin(), self.pixels());
        let px = |v: f32| (v * self.scale).round() as usize;
        let (left, top) = (px(l), px(t));
        // All of it has to be as large as the display server rounds it.
        let right = px(l + self.size.0 + r).saturating_sub(left + w);
        let bottom = px(t + self.size.1 + b).saturating_sub(top + h);
        Frame {
            margin: [left, top, right, bottom],
            radius: if soft { (RADIUS * self.scale).round() as usize } else { 0 },
            focused: focused || !self.is_free(),
            scale: self.scale,
        }
    }

    /// The contents in pixels.
    pub fn pixels(&self) -> (usize, usize) {
        let side = |v: f32| ((v * self.scale).round() as usize).max(1);
        (side(self.size.0), side(self.size.1))
    }
}

/// How to open a window.
#[derive(Clone, Debug, Default)]
pub struct Wanted {
    /// The corner of the contents, where windows know their place.
    pub at: Option<(f64, f64)>,
    pub size: (f32, f32),
    pub maximized: bool,
    pub full_screen: bool,
    /// Has the title bar of the system.
    pub system_bar: bool,
    /// What the desktop calls the start of the program that led to the window.
    pub startup: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shape {
    #[default]
    Arrow,
    Text,
    Hand,
    ResizeH,
    ResizeV,
    Edge(Edge),
    /// Something is dragged.
    Grab,
    /// Hidden while typing.
    None,
}

impl Shape {
    /// The name in CSS, then older ones.
    pub fn names(self) -> &'static [&'static str] {
        match self {
            Shape::Arrow => &["default", "left_ptr"],
            Shape::Text => &["text", "xterm"],
            Shape::Hand => &["pointer", "hand2", "hand1"],
            Shape::ResizeH => &["col-resize", "sb_h_double_arrow"],
            Shape::ResizeV => &["row-resize", "sb_v_double_arrow"],
            Shape::Grab => &["grabbing", "closedhand", "fleur"],
            Shape::Edge(Edge::Top) => &["n-resize", "top_side"],
            Shape::Edge(Edge::Bottom) => &["s-resize", "bottom_side"],
            Shape::Edge(Edge::Left) => &["w-resize", "left_side"],
            Shape::Edge(Edge::Right) => &["e-resize", "right_side"],
            Shape::Edge(Edge::TopLeft) => &["nw-resize", "top_left_corner"],
            Shape::Edge(Edge::TopRight) => &["ne-resize", "top_right_corner"],
            Shape::Edge(Edge::BottomLeft) => &["sw-resize", "bottom_left_corner"],
            Shape::Edge(Edge::BottomRight) => &["se-resize", "bottom_right_corner"],
            Shape::None => &[],
        }
    }
}

/// The two places that hold copied text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Board {
    Clipboard,
    /// Text that is selected, for the middle button of the mouse.
    Selection,
}

/// What is dragged out of a window.
#[derive(Clone, Debug, PartialEq)]
pub enum Dragged {
    File(PathBuf),
    /// A tab, which only our own windows take.
    Tab,
}

#[derive(Debug)]
pub enum Event {
    /// A window has a size now, or another one.
    Placed(WindowId, Placement),
    /// Where the corner of the contents is, if that is known at all.
    At(WindowId, (f64, f64)),
    /// The next frame may be drawn.
    Frame(WindowId),
    /// The picture is lost.
    Lost(WindowId),
    /// Whether anybody can see the window.
    Seen(WindowId, bool),
    Close(WindowId),
    Focus(WindowId, bool),
    Moved(WindowId, Point, u8),
    Left(WindowId),
    /// With the keys that are held and the time in milliseconds.
    Pressed(WindowId, Point, Button, u8, u32),
    Released(WindowId, Point, Button, u8),
    /// By points to the right and down, as the contents move.
    Scrolled(WindowId, Point, (f32, f32), u8),
    Key(WindowId, KeyPress),
    /// The control key went up.
    ControlUp(WindowId),
    /// Unfinished text of an input method, and what of it is selected.
    Composed(WindowId, String, Range<usize>),
    Committed(WindowId, String),
    /// Files or text from other applications.
    Dropped(WindowId, Point, Vec<PathBuf>, Option<String>),
    /// Something of ours is dragged above a window, or elsewhere.
    DraggedOver(Option<(WindowId, Point)>),
    /// It was let go there. Elsewhere there may be a place on the screen.
    DragEnded(Option<(WindowId, Point)>, Option<(f64, f64)>),
    /// The display server is gone.
    Gone,
}

pub trait Display {
    /// Tells when there are events.
    fn fd(&self) -> RawFd;
    /// When there are events without that, such as keys that repeat.
    fn due(&mut self) -> Option<Instant>;
    /// Takes what happened since, without waiting.
    fn events(&mut self) -> Vec<Event>;
    fn flush(&mut self);

    fn open(&mut self, id: WindowId, wanted: &Wanted);
    fn close(&mut self, id: WindowId);
    /// Shows a scene. Returns whether a frame event will follow.
    fn present(&mut self, id: WindowId, raster: &mut Raster, scene: &Scene, focused: bool) -> bool;
    /// Frees what is only needed to draw many frames.
    fn rest(&mut self);

    fn set_title(&mut self, id: WindowId, title: &str);
    fn set_cursor(&mut self, shape: Shape);
    /// Lets the user move the window with the button that is held.
    fn start_move(&mut self, id: WindowId);
    fn start_resize(&mut self, id: WindowId, edge: Edge);
    fn show_window_menu(&mut self, id: WindowId, at: Point);
    fn minimize(&mut self, id: WindowId);
    fn set_maximized(&mut self, id: WindowId, on: bool);
    fn set_full_screen(&mut self, id: WindowId, on: bool);
    /// Brings a window to the front. The token comes from who asked for it.
    fn activate(&mut self, id: WindowId, token: Option<&str>);
    /// A token with which another application may come to the front.
    fn activation_token(&mut self, id: WindowId) -> Option<String>;
    /// Names a window for dialogs of other processes.
    fn handle(&mut self, id: WindowId) -> String;

    fn text(&mut self, board: Board) -> Option<String>;
    fn set_text(&mut self, board: Board, text: &str);
    /// Drags something with the button that is held. The scene is what is seen
    /// at the mouse.
    fn start_drag(&mut self, id: WindowId, what: Dragged, raster: &mut Raster, icon: &Scene, size: Point);

    /// Shows or hides what is seen at the mouse.
    fn show_dragged(&mut self, on: bool);
    /// Ends it as if it had never begun, without an event.
    fn cancel_drag(&mut self);

    /// Where text is written, for the windows of input methods. Nothing if
    /// there is none to write to.
    fn set_caret(&mut self, id: WindowId, caret: Option<Rect>);
    /// Drops unfinished text.
    fn reset_input(&mut self, id: WindowId);
    /// Hands over what others may still need after the end.
    fn finish(&mut self) {}
}

/// Reads a list of files such as `file:///home/me/a%20b.txt`.
pub fn parse_uris(list: &str) -> Vec<PathBuf> {
    let lines = list.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    lines.filter_map(remex_config::path_of_url).collect()
}

/// What was dropped, which is a list of files or some text. Links are lists too.
pub fn dropped(bytes: &[u8], is_list: bool) -> (Vec<PathBuf>, Option<String>) {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let files = if is_list { parse_uris(&text) } else { vec![] };
    if !files.is_empty() {
        return (files, None);
    }
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    (files, Some(if is_list { lines().collect::<Vec<_>>().join("\n") } else { text }))
}

/// How far the wheel moves text with each step, in points.
pub const WHEEL: f32 = 54.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_in_lists() {
        let list = "# a comment\r\nfile:///tmp/a%20b.txt\r\nfile://host/tmp/%C3%A4\r\nhttp://x/y\r\n";
        assert_eq!(parse_uris(list), [PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/ä")]);
        assert_eq!(dropped(b"http://x/y\r\n", true), (vec![], Some("http://x/y".into())));
    }

    #[test]
    fn frames() {
        let mut p = Placement { size: (100.0, 50.5), scale: 1.5, shadow: true, ..Default::default() };
        assert_eq!(
            (p.pixels(), p.frame(true).margin, p.frame(true).radius),
            ((150, 76), [36, 27, 36, 45], 15)
        );
        p.shadow = false;
        assert_eq!((p.frame(true).margin, p.frame(true).radius), ([1; 4], 0));
        p.maximized = true;
        assert_eq!(p.frame(false), Frame { focused: true, scale: 1.5, ..Default::default() });
    }
}
