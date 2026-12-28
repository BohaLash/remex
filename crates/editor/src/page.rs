//! Tabs that show a document of a plugin, in HTML, instead of text.

use crate::app::App;
use crate::files::OpenFlags;
use crate::view::ViewId;
use crate::window::WindowId;
use remex_config::Value;
use std::rc::Rc;

#[derive(Clone, Default)]
pub struct Page {
    pub html: Rc<str>,
    /// Width and height, once it was laid out.
    pub size: (f32, f32),
    /// Id of an element to scroll to, and whether it has to be at the top.
    pub show: Option<(String, bool)>,
    /// Gets the links that are clicked, which are opened without it.
    pub on_navigate: Option<Rc<dyn Fn(&mut App, &str)>>,
    pub on_close: Option<Rc<dyn Fn(&mut App)>>,
}

impl App {
    /// Is there a document instead of text?
    pub fn is_page(&self, view: ViewId) -> bool {
        self.views.get(&view).is_some_and(|v| v.page.is_some())
    }

    /// Opens a tab with a document in the active group.
    pub fn new_page(&mut self, window: WindowId, name: &str, html: &str, transient: bool) -> ViewId {
        let v = self.new_view(None, None);
        let b = self.buffer_mut(v);
        (b.name, b.scratch, b.read_only) = (name.to_owned(), true, true);
        self.set_page(v, html);
        self.add_tab(window, v, OpenFlags { transient, ..OpenFlags::default() });
        v
    }

    pub fn set_page(&mut self, view: ViewId, html: &str) {
        self.view_mut(view).page.get_or_insert_default().html = html.into();
        self.redraw = true;
    }

    /// Scrolls to an element: to the top, or only as far as needed.
    pub fn show_in_page(&mut self, view: ViewId, id: &str, top: bool) {
        if let Some(page) = &mut self.view_mut(view).page {
            page.show = Some((id.to_owned(), top));
            self.redraw = true;
        }
    }
}

/// Keys that move a cursor in text scroll a document.
pub fn run(app: &mut App, view: ViewId, name: &str, args: &Value) -> bool {
    let v = app.view_mut(view);
    let line = f64::from(v.line_height());
    let forward = if args.bool("forward").unwrap_or(true) { 1.0 } else { -1.0 };
    let to = match (name, args.str("by").or(args.str("to"))) {
        ("move", Some("lines")) => v.scroll.1 + forward * line * 2.0,
        ("move", Some("pages")) => v.scroll.1 + forward * (f64::from(v.size.1) - line).max(line),
        ("move_to", Some("bof")) => 0.0,
        ("move_to", Some("eof")) => f64::MAX,
        ("scroll_lines", _) => v.scroll.1 - args.get("amount").and_then(Value::as_f64).unwrap_or(1.0) * line,
        _ => return false,
    };
    v.scroll.1 = to;
    v.clamp_scroll();
    true
}
