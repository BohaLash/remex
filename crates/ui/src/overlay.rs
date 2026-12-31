//! What lies on top of the window: lists with an input, completions, popups.

use crate::float;
use crate::html;
use crate::paint::Painter;
use crate::panel;
use crate::scene::{FontSpec, Rect};
use crate::text;
use crate::ui::{Source, Target, Ui};
use remex_editor::symbols::Kind;
use remex_editor::{App, ViewId};
use remex_theme::{Attrs, Color, Node, Props};
use std::rc::Rc;

/// The rectangle that keeps the mouse from what is below, if there is one.
pub fn cover(ui: &Ui, _app: &App) -> Option<Rect> {
    let m = ui.mouse?;
    ui.covers.iter().find(|c| c.contains(m)).copied()
}

pub fn draw(ui: &mut Ui, p: &mut Painter, app: &mut App) {
    ui.covers.clear();
    let taken = completions(ui, p, app);
    popup(ui, p, app, taken);
    list(ui, p, app);
    float::draw(ui, p);
}

fn shadow(p: &mut Painter, r: Rect) {
    p.shadow(Rect::new(r.x, r.y + 4.0, r.w, r.h), Color::BLACK.with_alpha(0.35), 14.0);
}

fn backdrop(p: &mut Painter, props: &Props, r: Rect) {
    if let Some(c) = props.color("border_color") {
        p.outline(r, c, props.num("corner_radius").unwrap_or(0.0), 1.0);
    }
}

fn list(ui: &mut Ui, p: &mut Painter, app: &mut App) {
    let Some(window) = app.window(ui.window) else { return };
    let Some(o) = &window.overlay else { return };
    let (input, placeholder) = (o.input, o.placeholder.clone());
    let rows = o.rows.clone();
    let selected = o.selected;
    let has_list = o.kind_name() != "input";
    // Only the rows on the screen are needed.
    const ROW: f32 = 26.0;
    let width = (ui.size.0 * 0.6).clamp(320.0, 620.0).min(ui.size.0 - 20.0);
    let top = match ui.title_bar.0 {
        title if title > 0.0 => title + 4.0,
        _ if window.tabs_visible => 34.0,
        _ => 4.0,
    };
    let space = ((ui.size.1 - top - 80.0) / ROW).max(3.0) as usize;
    let shown = rows.len().min(space).min(14);
    let mut scroll = o.scroll.round() as usize;
    if ui.overlay_selected != Some(selected) {
        // The selected row moved, so it should be visible.
        scroll = scroll.max((selected + 1).saturating_sub(shown)).min(selected);
    }
    scroll = scroll.min(rows.len().saturating_sub(shown));
    let items: Vec<_> =
        rows.iter().skip(scroll).take(shown).map(|r| (o.items[r.item].clone(), r.at.clone())).collect();
    let kinds = o.items.iter().take(200).any(|i| i.kind != Kind::Ambiguous);
    ui.overlay_selected = Some(selected);
    ui.overlay_rows = shown;
    let list_h = if has_list { shown as f32 * ROW } else { 0.0 };
    let empty = has_list && rows.is_empty();
    let nothing = if empty { remex_editor::quick::nothing_found(app, ui.window) } else { "" };
    let height = 40.0 + list_h + if empty { ROW } else { 0.0 } + if list_h > 0.0 { 5.0 } else { 0.0 };
    let r = Rect::new(((ui.size.0 - width) / 2.0).round(), top, width, height);
    if let Some(o) = app.window_mut(ui.window).and_then(|w| w.overlay.as_mut()) {
        o.scroll = scroll as f32;
    }
    ui.covers.push(r);
    ui.hit(Rect::new(0.0, 0.0, ui.size.0, ui.size.1), Target::Outside);
    ui.hit(r, Target::Nothing);
    p.on_top(|p| {
        shadow(p, r);
        p.node("overlay_control", Attrs::default(), 0, r, |p, props| {
            backdrop(p, props, r);
            let mut inner = r.inset([5.0, 5.0, 5.0, 5.0]);
            let place = inner.cut_top(30.0);
            input_field(ui, p, app, input, place, &placeholder);
            inner.y += 1.0;
            p.node("quick_panel", Attrs::default(), 0, inner, |p, _| {
                if empty {
                    let label = p.props("quick_panel_label", Attrs::default());
                    let font = p.font(&label, 12.0);
                    let color = p.text_color(&label).fade(0.6);
                    p.label(font, nothing, inner.inset([10.0, 0.0, 10.0, inner.h - ROW]), color);
                }
                for (i, (item, at)) in items.iter().enumerate() {
                    let n = scroll + i;
                    let place = Rect::new(inner.x, inner.y + i as f32 * ROW, inner.w, ROW);
                    let on = n == selected;
                    ui.hit(place.intersect(&p.clip()), Target::OverlayRow(n));
                    let hover = p.hovered(place);
                    let attrs = Attrs::default().with(Attrs::SELECTED, on).with(Attrs::HOVER, hover);
                    p.node("quick_panel_row", attrs, n as u64, place, |p, _| {
                        let mut c = place.inset([8.0, 0.0, 10.0, 0.0]);
                        if kinds {
                            let k = c.cut_left(22.0);
                            kind(p, item.kind, k.center(18.0, 18.0));
                            c.cut_left(6.0);
                        }
                        let label = p.props("quick_panel_label", attrs);
                        let font = p.font(&label, 12.0);
                        if !item.annotation.is_empty() {
                            let small = p.props("quick_panel_label key_binding", attrs);
                            let small_font = p.font(&small, 11.0);
                            let w = p.text_width(small_font, &item.annotation) + 8.0;
                            let color = p.text_color(&small).fade(0.65);
                            let place = c.cut_right(w.min(c.w / 2.0));
                            p.label(small_font, &item.annotation, place.inset([8.0, 0.0, 0.0, 0.0]), color);
                        }
                        let colors = label_colors(p, &label, on);
                        let end = p.marked_label(font, &item.label, at, c, colors);
                        if !item.details.is_empty() {
                            let path = p.props("quick_panel_path_label", attrs);
                            let font = p.font(&path, 11.0);
                            let left = Rect::new(end + 12.0, c.y, (c.right() - end - 12.0).max(0.0), c.h);
                            let color = p.text_color(&path);
                            p.label(font, &item.details, left, color);
                        }
                    });
                }
                if rows.len() > shown && shown > 0 {
                    let track = Rect::new(inner.right() - 8.0, inner.y, 9.0, list_h);
                    let size = (shown as f32 / rows.len() as f32 * list_h).max(24.0);
                    let at = scroll as f32 / (rows.len() - shown) as f32 * (list_h - size);
                    let thumb = Rect::new(track.x, track.y + at, 9.0, size);
                    let dark = p.scheme_background.brightness() < 0.5;
                    ui.scroll_bar(p, Target::OverlayScroll, track, thumb, dark, scroll as f32);
                }
            });
        });
    });
}

fn label_colors(p: &Painter, props: &Props, selected: bool) -> [Color; 2] {
    let plain = p.text_color(props);
    let pick = |on: &str, off: &str, old: Color| {
        let c = if selected { props.color(on).or(props.color(off)) } else { props.color(off) };
        c.unwrap_or(old)
    };
    let a = pick("selected_fg", "fg", plain);
    [a, pick("selected_match_fg", "match_fg", a)]
}

fn input_field(ui: &mut Ui, p: &mut Painter, app: &mut App, v: remex_editor::ViewId, r: Rect, hint: &str) {
    let h = app.view(v).line_height();
    let empty = app.buffer(v).rope.is_empty();
    // Themes may tint the field with the background of its own scheme.
    let before = std::mem::replace(&mut p.scheme_background, text::scheme_of(app, v).background());
    p.node("text_line_control", Attrs::FOCUSED, v.0, r, |p, props| {
        if let Some(c) = props.color("border_color") {
            p.outline(r, c, props.num("corner_radius").unwrap_or(4.0), 1.0);
        }
        let inner = r.inset([7.0, (r.h - h) / 2.0, 7.0, (r.h - h) / 2.0]);
        if empty {
            let props = p.props("quick_panel_label", Attrs::default());
            let font = p.font(&props, 12.0);
            let color = p.text_color(&props).fade(0.45);
            p.label(font, hint, inner.inset([5.0, 0.0, 0.0, 0.0]), color);
        }
        text::draw(ui, p, app, ui.window, v, inner, text::Look { focused: true, ..Default::default() });
    });
    p.scheme_background = before;
}

/// The small colored letter for functions, types and so on.
fn kind(p: &mut Painter, k: Kind, r: Rect) {
    let (class, letter) = k.style();
    if letter.is_empty() {
        return;
    }
    let class: &'static str = match class {
        "kind_keyword" => "kind_container kind_keyword",
        "kind_type" => "kind_container kind_type",
        "kind_function" => "kind_container kind_function",
        "kind_namespace" => "kind_container kind_namespace",
        "kind_navigation" => "kind_container kind_navigation",
        "kind_markup" => "kind_container kind_markup",
        "kind_variable" => "kind_container kind_variable",
        "kind_snippet" => "kind_container kind_snippet",
        _ => "kind_container kind_ambiguous",
    };
    p.node(class, Attrs::default(), 0, r, |p, _| {
        let label = p.props("kind_label", Attrs::default());
        let font = p.backend.font(&FontSpec {
            family: String::new(),
            size: label.num("font.size").unwrap_or(11.0),
            bold: label.bool("font.bold", true),
            italic: label.bool("font.italic", true),
        });
        let color = p.text_color(&label);
        let w = p.text_width(font, letter);
        p.label(font, letter, r.center(w, r.h), color);
    });
}

/// Where a list next to a position fits: below it, or else above.
fn beside(ui: &Ui, caret: Rect, w: f32, h: f32) -> Rect {
    let x = caret.x.min(ui.size.0 - w - 6.0).max(4.0);
    let below = caret.bottom() + 3.0;
    let y = if below + h > ui.size.1 - 4.0 && caret.y > h { caret.y - h - 3.0 } else { below };
    Rect::new(x.round(), y.round(), w, h)
}

/// A short text near what it is about.
pub fn tip(ui: &Ui, p: &mut Painter, about: Rect, text: &str) {
    let props = p.props("tool_tip_control", Attrs::default());
    let label = p.props("tool_tip_label_control", Attrs::default());
    let font = p.font(&label, 12.0);
    let margin = props.margin("content_margin").map(|m| m.max(4.0));
    let w = (p.text_width(font, text) + margin[0] + margin[2]).min(ui.size.0 - 12.0);
    let r = beside(ui, about, w.ceil(), 14.0 + margin[1] + margin[3]);
    p.on_top(|p| {
        shadow(p, r);
        let own = p.scheme_background;
        let front = if own.luminance() < 0.5 { Color::WHITE } else { Color::BLACK };
        if props.layers.is_empty() {
            p.rounded(r, front.fade(0.12).over(own), 4.0);
            p.outline(r, front.fade(0.2), 4.0, 1.0);
        }
        p.leaf("tool_tip_control", Attrs::default(), 0, r);
        let color = if props.layers.is_empty() { front.fade(0.9) } else { p.text_color(&label) };
        p.label(font, text, r.inset(margin), color);
    });
}

/// Returns where the list is.
fn completions(ui: &mut Ui, p: &mut Painter, app: &mut App) -> Option<Rect> {
    let v = app.completions.view().filter(|v| app.window_of(*v) == Some(ui.window))?;
    let caret = ui.caret_rect(app)?;
    let selected = app.completions.selected;
    let all = &app.completions.shown;
    let rows = all.len().min(12);
    if ui.completion_selected != Some(selected) {
        let from = (selected + 1).saturating_sub(rows);
        ui.completion_scroll = ui.completion_scroll.max(from).min(selected);
    }
    ui.completion_selected = Some(selected);
    ui.completion_scroll = ui.completion_scroll.min(all.len() - rows);
    let scroll = ui.completion_scroll;
    let list: Vec<_> = all.iter().skip(scroll).take(rows).cloned().collect();
    let total = all.len();
    let details = all.get(selected).map(|s| s.item.details.clone()).filter(|d| !d.is_empty());
    let fonts = text::Fonts::new(p, app, v);
    let font = fonts.regular();
    let em = app.view(v).measure().em();
    let prefix = app.view(v).selection.first().b.saturating_sub(app.completions.start);
    p.path.push(Node { class: "auto_complete", attrs: Attrs::default() });
    let hint = p.props("auto_complete_hint", Attrs::default());
    p.path.pop();
    let hint_font = p.font(&hint, 11.0);
    let row_h = (app.view(v).line_height() + 3.0).max(20.0);
    let wide = |p: &Painter, s: &remex_editor::complete::Shown| {
        p.text_width(font, &s.item.trigger) + p.text_width(hint_font, &s.item.annotation) + 62.0
    };
    let w = list.iter().map(|s| wide(p, s)).fold(180.0, f32::max).min(560.0).min(ui.size.0 - 12.0).ceil();
    let foot = if details.is_some() { 24.0 } else { 0.0 };
    let anchor = Rect { x: caret.x - prefix as f32 * em - 30.0, ..caret };
    let r = beside(ui, anchor, w, rows as f32 * row_h + 4.0 + foot);
    ui.covers.push(r);
    ui.hit(r, Target::CompletionScroll);
    p.on_top(|p| {
        shadow(p, r);
        p.node("auto_complete", Attrs::brightness(p.scheme_background), 0, r, |p, props| {
            backdrop(p, props, r);
            let inner = r.inset([2.0, 2.0, 2.0, 2.0]);
            for (i, s) in list.iter().enumerate() {
                let n = scroll + i;
                let place = Rect::new(inner.x, inner.y + i as f32 * row_h, inner.w, row_h);
                ui.hit(place.intersect(&p.clip()), Target::CompletionRow(n));
                let on = n == selected;
                let attrs = Attrs::default().with(Attrs::SELECTED, on);
                p.node("table_row", attrs, n as u64, place, |p, _| {
                    let mut c = place;
                    let k = c.cut_left(22.0);
                    kind(p, s.item.kind, k.center(17.0, 17.0));
                    c.cut_left(5.0);
                    let label = p.props("auto_complete_label", attrs);
                    let colors = label_colors(p, &label, on);
                    let end = p.marked_label(font, &s.item.trigger, &s.at, c, colors);
                    let left = Rect::new(end + 16.0, c.y, (c.right() - end - 24.0).max(0.0), c.h);
                    let w = p.text_width(hint_font, &s.item.annotation).min(left.w);
                    let place = Rect::new(left.right() - w, left.y, w, left.h);
                    let color = colors[0].fade(hint.num("opacity").unwrap_or(0.6));
                    p.label(hint_font, &s.item.annotation, place, color);
                });
            }
            if let Some(d) = &details {
                let place = Rect::new(inner.x, r.bottom() - foot, inner.w, foot);
                let label = p.props("auto_complete_label", Attrs::default());
                let color = p.text_color(&label).fade(0.7);
                p.rect(Rect::new(place.x, place.y, place.w, 1.0), color.fade(0.2));
                p.label(hint_font, d, place.inset([8.0, 0.0, 8.0, 0.0]), color);
            }
            if total > rows {
                let h = rows as f32 * row_h;
                let track = Rect::new(inner.right() - 8.0, inner.y, 9.0, h);
                let size = (rows as f32 / total as f32 * h).max(20.0);
                let at = scroll as f32 / (total - rows) as f32 * (h - size);
                let thumb = Rect::new(track.x, track.y + at, 9.0, size);
                let dark = p.scheme_background.brightness() < 0.5;
                ui.scroll_bar(p, Target::CompletionScroll, track, thumb, dark, scroll as f32);
            }
        });
    });
    about_completion(ui, p, app, v, r);
    Some(r)
}

/// Lays out HTML of a plugin for a small window.
fn page(p: &Painter, app: &App, v: ViewId, source: &str, width: f32) -> html::Doc {
    let settings = &app.view(v).settings;
    let base = html::Base {
        mono: text::mono_family(settings),
        size: (settings.float("font_size", 12.0) as f32).min(13.0),
        code: false,
        line: None,
        margins: false,
        body: [0.0; 4],
        width: width - 20.0,
        fill: false,
    };
    html::layout(p, source, &text::scheme_of(app, v), &base)
}

/// Draws it, and tells where its links are.
fn card(
    p: &mut Painter,
    app: &App,
    v: ViewId,
    doc: &html::Doc,
    r: Rect,
    mut link: impl FnMut(&Painter, Rect, Rc<html::Link>),
) {
    let scheme = text::scheme_of(app, v);
    p.on_top(|p| {
        shadow(p, r);
        let bg = doc.background.unwrap_or_else(|| {
            let f = scheme.foreground();
            f.fade(0.07).over(scheme.background())
        });
        p.rounded(r, bg, 5.0);
        p.outline(r, scheme.foreground().fade(0.18), 5.0, 1.0);
        p.clipped(r, |p| {
            for (area, to) in html::draw(p, doc, r.x + 10.0, r.y + 6.0) {
                link(p, area, to);
            }
        });
    });
}

/// What a plugin has to say about the selected completion, next to the list if
/// there is room.
fn about_completion(ui: &mut Ui, p: &mut Painter, app: &App, v: ViewId, list: Rect) {
    let Some(source) = app.completions.about.clone() else { return };
    let (right, left) = (ui.size.0 - list.right() - 10.0, list.x - 10.0);
    let room = right.max(left).min(420.0);
    if room < 160.0 {
        return;
    }
    let doc = page(p, app, v, &source, room);
    let (w, h) = ((doc.width + 20.0).min(room).ceil(), (doc.height + 12.0).min(320.0).ceil());
    let x = if right >= w { list.right() + 4.0 } else { list.x - w - 4.0 };
    let y = list.y.min(ui.size.1 - h - 4.0).max(4.0);
    let r = Rect::new(x.round(), y.round(), w, h);
    ui.covers.push(r);
    ui.hit(r, Target::Popup);
    card(p, app, v, &doc, r, |_, _, _| {});
}

fn popup(ui: &mut Ui, p: &mut Painter, app: &mut App, list: Option<Rect>) {
    let Some(pop) = &app.popup else { return };
    let v = pop.view;
    if app.window_of(v) != Some(ui.window) || !app.views.contains_key(&v) {
        return;
    }
    let (at, width, height) = (pop.at, pop.max_width.min(ui.size.0 - 40.0), pop.max_height);
    let source = pop.html.clone();
    let Some(place) = ui.position_rect(app, v, at) else { return };
    let doc = page(p, app, v, &source, width);
    let (w, h) = (doc.width + 20.0, (doc.height + 12.0).min(height.max(60.0)));
    let mut r = beside(ui, place, w.ceil(), h.ceil());
    if pop.above {
        // Completions are above if there is no room below.
        let taken = list.is_some_and(|l| l.y < place.y);
        let fits = place.y > r.h + 4.0;
        r.y = if fits && !taken { place.y - r.h - 3.0 } else { place.bottom() + 3.0 }.round();
    }
    ui.covers.push(r);
    ui.hit(r, Target::Popup);
    card(p, app, v, &doc, r, |p, area, link| {
        ui.hit(area.intersect(&p.clip()), Target::Link(Source::Popup, link));
    });
    let _ = panel::field;
}
