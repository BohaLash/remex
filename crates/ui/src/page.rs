//! Tabs that show a document of a plugin.

use crate::html::{self, Base, Doc};
use crate::paint::Painter;
use crate::scene::Rect;
use crate::text;
use crate::ui::{Source, Target, Ui};
use remex_editor::{App, ViewId};
use remex_theme::ColorScheme;
use std::rc::Rc;

/// A document as it was laid out, and what for.
pub struct Laid {
    html: Rc<str>,
    scheme: Rc<ColorScheme>,
    base: Base,
    doc: Rc<Doc>,
}

/// Space around a document: at the top and bottom, and at the sides.
const AROUND: (f32, f32) = (10.0, 8.0);

pub fn draw(ui: &mut Ui, p: &mut Painter, app: &mut App, v: ViewId, r: Rect) {
    let scheme = text::scheme_of(app, v);
    let view = app.view_mut(v);
    let line = view.line_height();
    let Some(page) = &mut view.page else { return };
    let base = Base {
        mono: text::mono_family(&view.settings),
        size: view.settings.float("font_size", 12.0) as f32,
        code: true,
        line: Some(line),
        margins: true,
        width: (r.w - AROUND.1 * 2.0).max(40.0),
    };
    let known = &mut ui.views.entry(v).or_default().page;
    let fits = |l: &Laid| Rc::ptr_eq(&l.html, &page.html) && Rc::ptr_eq(&l.scheme, &scheme) && l.base == base;
    let doc = match known.as_ref().filter(|l| fits(l)) {
        Some(l) => l.doc.clone(),
        None => {
            let doc = Rc::new(html::layout(p, &page.html, &scheme, &base));
            *known = Some(Laid { html: page.html.clone(), scheme: scheme.clone(), base, doc: doc.clone() });
            doc
        }
    };
    page.size = (doc.width + AROUND.1 * 2.0, doc.height + AROUND.0 * 2.0);
    view.size = (r.w, r.h);
    view.clamp_scroll();
    if view.animate(p.animations.seconds) {
        ui.moving = true;
    }
    let (x, y) = (r.x + AROUND.1 - view.scroll.0, r.y + AROUND.0 - view.shown_y as f32);
    ui.hit(r, Target::Page(v));
    p.clipped(r, |p| {
        p.rect(r, doc.background.unwrap_or(scheme.background()));
        for (area, href) in html::draw(p, &doc, x, y) {
            ui.hit(area.intersect(&r), Target::Link(Source::Page, href));
        }
    });
    text::scroll_bars(ui, p, app, v, &scheme, r, 0.0);
}
