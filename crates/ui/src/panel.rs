//! Panels at the bottom: find, replace, console and output.

use crate::paint::{self, Painter};
use crate::scene::Rect;
use crate::text::{self, Look};
use crate::ui::{Target, Ui, args};
use remex_config::Value;
use remex_editor::App;
use remex_editor::window::Focus;
use remex_theme::{Attrs, Color};

/// Height of an input field around its text.
const INPUT: f32 = 26.0;
const GAP: f32 = 6.0;

/// Draws the open panel at the bottom of `r` and takes its place away.
pub fn draw(ui: &mut Ui, p: &mut Painter, app: &mut App, r: &mut Rect) {
    let Some(window) = app.window(ui.window) else { return };
    let Some(panel) = window.panel.clone() else { return };
    let height = window.panel_height.min(r.h - 60.0).max(40.0);
    match panel.as_str() {
        "find" | "replace" | "incremental_find" | "find_in_files" => {
            let rows = match panel.as_str() {
                "replace" => 2.0,
                "find_in_files" => 3.0,
                _ => 1.0,
            };
            let place = r.cut_bottom(rows * (INPUT + GAP) + GAP + 1.0);
            find(ui, p, app, &panel, place);
        }
        "console" => {
            let place = r.cut_bottom(height);
            let inner = frame(ui, p, place);
            let mut inner = inner;
            let input = inner.cut_bottom(INPUT + GAP).inset([GAP, 0.0, GAP, GAP]);
            let out = app.widget(ui.window, "console");
            text::draw(ui, p, app, ui.window, out, inner, Look { filled: true, ..Look::default() });
            field(ui, p, app, "console:input", input, "Lua");
            ui.hit(Rect::new(place.x, place.y - 3.0, place.w, 6.0), Target::PanelEdge);
        }
        name => {
            let place = r.cut_bottom(height);
            let mut inner = frame(ui, p, place);
            let input = name.replacen("output.", "input.", 1);
            if app.window(ui.window).is_some_and(|w| w.inputs.contains_key(&input)) {
                let below = inner.cut_bottom(INPUT + GAP * 2.0).inset([GAP; 4]);
                field(ui, p, app, &input, below, "");
            }
            let v = app.widget(ui.window, name);
            let focused =
                app.window(ui.window).is_some_and(|w| w.focus == Focus::Panel && w.focused_view() == Some(v));
            text::draw(ui, p, app, ui.window, v, inner, Look { focused, filled: true, minimap: false });
            let b = Rect::new(inner.right() - 30.0, inner.y + 4.0, 18.0, 18.0);
            close_button(ui, p, b);
            ui.hit(Rect::new(place.x, place.y - 3.0, place.w, 6.0), Target::PanelEdge);
        }
    }
}

fn frame(ui: &mut Ui, p: &mut Painter, place: Rect) -> Rect {
    ui.hit(place, Target::Nothing);
    p.leaf("panel_control", Attrs::default(), 0, place);
    let props = p.props("panel_control", Attrs::default());
    let line = props.color("border_color").unwrap_or(Color::BLACK.with_alpha(0.25));
    p.rect(Rect::new(place.x, place.y, place.w, 1.0), line);
    place.inset([0.0, 1.0, 0.0, 0.0])
}

fn close_button(ui: &mut Ui, p: &mut Painter, r: Rect) {
    let a = Attrs::default().with(Attrs::HOVER, p.hovered(r));
    p.icon("panel_close_button", a, 0, r, paint::cross);
    ui.hit(r, Target::Command("hide_panel", args(&[("cancel", true.into())])));
}

/// An input with the look of the theme. Returns nothing, but clicks go to it.
pub fn field(ui: &mut Ui, p: &mut Painter, app: &mut App, name: &str, r: Rect, hint: &str) {
    let v = app.widget(ui.window, name);
    let window = app.window(ui.window).expect("still open");
    let focused = window.focused_view() == Some(v);
    let attrs = Attrs::default().with(Attrs::FOCUSED, focused);
    let h = app.view(v).line_height();
    let empty = app.buffer(v).rope.is_empty();
    // Themes may tint the field with the background of its own scheme.
    let before = std::mem::replace(&mut p.scheme_background, text::scheme_of(app, v).background());
    p.node("text_line_control", attrs, v.0, r, |p, props| {
        if let Some(c) = props.color("border_color") {
            p.outline(r, c, props.num("corner_radius").unwrap_or(4.0), 1.0);
        }
        let inner = r.inset([7.0, (r.h - h) / 2.0, 7.0, (r.h - h) / 2.0]);
        let scheme = text::scheme_of(app, v);
        if empty {
            let props = p.props("label_control", Attrs::default());
            let font = p.font(&props, 12.0);
            p.label(font, hint, inner.inset([5.0, 0.0, 0.0, 0.0]), scheme.foreground().fade(0.35));
        }
        text::draw(ui, p, app, ui.window, v, inner, Look { focused, ..Look::default() });
    });
    p.scheme_background = before;
    // The margins around the text belong to the field as well.
    ui.hits.insert(ui.hits.len() - 1, (r, Target::Text(v)));
}

/// Draws a push button and returns its width.
fn button(
    ui: &mut Ui,
    p: &mut Painter,
    label: &str,
    right: f32,
    y: f32,
    command: &'static str,
    a: Value,
) -> f32 {
    p.path.push(remex_theme::Node { class: "button_control", attrs: Attrs::default() });
    let props = p.props("label_control", Attrs::default());
    p.path.pop();
    let font = p.font(&props, 12.0);
    let w = (p.text_width(font, label) + 22.0).ceil().max(64.0);
    let r = Rect::new(right - w, y, w, INPUT);
    let attrs = Attrs::default().with(Attrs::HOVER, p.hovered(r));
    p.node("button_control", attrs, y as u64 * 10_000 + right as u64, r, |p, _| {
        let props = p.props("label_control", Attrs::default());
        let color = p.text_color(&props);
        let wide = p.text_width(font, label);
        p.label(font, label, r.center(wide, r.h), color);
    });
    ui.hit(r, Target::Command(command, a));
    w
}

type Toggle = (&'static str, &'static str, &'static str, bool);

fn find(ui: &mut Ui, p: &mut Painter, app: &mut App, panel: &str, place: Rect) {
    let mut r = frame(ui, p, place).inset([GAP + 2.0, GAP, GAP + 2.0, GAP]);
    let f = app.find.clone();
    let all: [Toggle; 7] = [
        ("icon_regex", ".*", "toggle_regex", f.regex),
        ("icon_case", "Aa", "toggle_case_sensitive", f.case),
        ("icon_whole_word", "“”", "toggle_whole_word", f.word),
        ("icon_wrap", "↻", "toggle_wrap", f.wrap),
        ("icon_in_selection", "▤", "toggle_in_selection", f.in_selection),
        ("icon_highlight", "◌", "toggle_highlight", f.highlight),
        ("icon_preserve_case", "aA", "toggle_preserve_case", f.preserve_case),
    ];
    let wanted: &[usize] = match panel {
        "find" => &[0, 1, 2, 3, 4, 5],
        "replace" => &[0, 1, 2, 6, 3, 4, 5],
        "find_in_files" => &[0, 1, 2, 6],
        _ => &[0, 1, 2, 5],
    };
    // Options at the left in two rows if there is room.
    let toggles: Vec<Toggle> = wanted.iter().map(|i| all[*i]).collect();
    let per_row = if panel == "replace" { 4 } else { toggles.len() };
    let left = r.cut_left(per_row as f32 * 27.0 + GAP);
    for (i, (class, label, command, on)) in toggles.iter().enumerate() {
        let b = Rect::new(
            left.x + (i % per_row) as f32 * 27.0,
            left.y + (i / per_row) as f32 * (INPUT + GAP),
            26.0,
            INPUT,
        );
        toggle(ui, p, class, label, command, *on, b);
    }
    let close = r.cut_right(22.0);
    close_button(ui, p, Rect::new(close.right() - 18.0, close.y + 4.0, 18.0, 18.0));
    // Buttons at the right, in columns that line up.
    let closing = || args(&[("close_panel", true.into())]);
    let none = || Value::Null;
    let rows: Vec<Vec<(&str, &'static str, Value)>> = match panel {
        "find" => vec![vec![
            ("Find All", "find_all", closing()),
            ("Find Prev", "find_prev", none()),
            ("Find", "find_next", none()),
        ]],
        "replace" => vec![
            vec![("Find All", "find_all", closing()), ("Find", "find_next", none())],
            vec![("Replace All", "replace_all", none()), ("Replace", "replace_next", none())],
        ],
        "find_in_files" => {
            vec![vec![("Find", "find_all", none())], vec![], vec![("Replace", "replace_all", none())]]
        }
        _ => vec![vec![]],
    };
    let mut widest: f32 = 0.0;
    let top = r.y;
    for (i, row) in rows.into_iter().enumerate() {
        let mut x = r.right();
        for (label, command, a) in row {
            x -= button(ui, p, label, x, top + i as f32 * (INPUT + GAP), command, a) + GAP;
        }
        widest = widest.max(r.right() - x);
    }
    r.w -= widest + 2.0;
    let fields: &[(&str, &str)] = match panel {
        "replace" => &[("find", "Find"), ("replace", "Replace with")],
        "find_in_files" => &[
            ("find", "Find"),
            ("where", "Where: open folders, or *.rs, -tests, /a/folder"),
            ("replace", "Replace with"),
        ],
        _ => &[("find", "Find")],
    };
    for (i, (name, hint)) in fields.iter().enumerate() {
        let place = Rect::new(r.x, r.y + i as f32 * (INPUT + GAP), r.w, INPUT);
        field(ui, p, app, &format!("{panel}:{name}"), place, hint);
    }
}

fn toggle(
    ui: &mut Ui,
    p: &mut Painter,
    class: &'static str,
    label: &str,
    command: &'static str,
    on: bool,
    r: Rect,
) {
    let hover = p.hovered(r);
    let attrs = Attrs::default().with(Attrs::SELECTED, on).with(Attrs::HOVER, hover);
    p.node("icon_button_control", attrs, r.x as u64, r, |p, props| {
        let icon = p.props(class, attrs);
        if icon.layers.iter().any(|l| l.texture.is_some()) {
            p.leaf(class, attrs, 0, r);
        } else {
            let color = icon.color("color").or(props.color("color")).unwrap_or(p.text_color(props));
            let font = p.font(props, 11.0);
            let w = p.text_width(font, label);
            p.label(font, label, r.center(w, r.h), color);
        }
    });
    ui.hit(r, Target::Command(command, Value::Null));
}
