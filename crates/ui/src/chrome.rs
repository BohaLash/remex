//! Tabs, side bar and status bar.

use crate::paint::{self, Painter};
use crate::scene::{FontSpec, Rect};
use crate::text::{self, Look};
use crate::ui::{TabRow, Target, Ui, args};
use remex_config::Value;
use remex_editor::window::Focus;
use remex_editor::{App, ViewId};
use remex_theme::{Attrs, Color, Props};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Scroll positions from here on are a share of the whole instead.
pub const SHARE: f64 = 1e12;

/// Buttons are as large as their margins.
fn button_size(props: &Props, default: f32) -> (f32, f32) {
    let [l, t, r, b] = props.margin("content_margin");
    if l + r <= 0.0 || t + b <= 0.0 { (default, default) } else { (l + r, t + b) }
}

// Tabs

pub fn groups(ui: &mut Ui, p: &mut Painter, app: &mut App, r: Rect) {
    let Some(w) = app.window(ui.window) else { return };
    let (layout, count) = (w.layout.clone(), w.groups.len());
    let show_tabs = w.has_tab_bar();
    ui.tab_scroll.resize(count, 0.0);
    ui.tab_shown.resize(count, None);
    let at = |list: &[f32], i: usize| list.get(i).copied().unwrap_or(1.0);
    for (g, cell) in layout.cells.iter().enumerate().take(count) {
        let x = (r.x + at(&layout.cols, cell[0]) * r.w).round();
        let y = (r.y + at(&layout.rows, cell[1]) * r.h).round();
        let right = (r.x + at(&layout.cols, cell[2]) * r.w).round();
        let bottom = (r.y + at(&layout.rows, cell[3]) * r.h).round();
        let c = Rect::new(x, y, right - x, bottom - y);
        p.clipped(c, |p| group(ui, p, app, g, c, show_tabs, y == r.y));
    }
    let props = p.props("grid_layout_control", Attrs::default());
    let color = props.color("border_color").unwrap_or(Color::BLACK.with_alpha(0.3));
    let size = props.num("border_size").unwrap_or(1.0);
    for (vertical, lines) in [(true, &layout.cols), (false, &layout.rows)] {
        for (i, share) in lines.iter().enumerate().skip(1).take(lines.len().saturating_sub(2)) {
            let line = match vertical {
                true => Rect::new((r.x + share * r.w).round(), r.y, size, r.h),
                false => Rect::new(r.x, (r.y + share * r.h).round(), r.w, size),
            };
            p.rect(line, color);
            let grab = if vertical {
                line.inset([-3.0, 0.0, -3.0, 0.0])
            } else {
                line.inset([0.0, -3.0, 0.0, -3.0])
            };
            ui.hit(grab, Target::Split(vertical, i));
        }
    }
}

fn group(ui: &mut Ui, p: &mut Painter, app: &mut App, g: usize, mut r: Rect, show_tabs: bool, top: bool) {
    let window = app.window(ui.window).expect("checked by the caller");
    let group = window.groups[g].clone();
    let is_active = window.active_group == g;
    let focus = window.focused_view();
    let minimap = window.minimap_visible && !window.distraction_free;
    let free = window.distraction_free;
    let alone = window.groups.len() == 1;
    if show_tabs {
        let props = p.props("tabset_control", Attrs::default());
        let height = props.num("tab_height").unwrap_or(30.0) + props.margin("content_margin")[1].min(8.0);
        // At the top the tabs are in the title bar, however tall the theme
        // wants them, next to the buttons of the window.
        let title = if top { ui.title_bar.0 } else { 0.0 };
        let buttons = if title > 0.0 { ui.after_buttons(app) } else { 0.0 };
        let strip = r.cut_top(if title > 0.0 { title } else { height });
        tabs(ui, p, app, g, strip, is_active, (buttons - strip.x).max(0.0));
    }
    let mut shown: Vec<ViewId> =
        group.tabs.iter().chain(&group.transient).copied().filter(|v| group.selected.contains(v)).collect();
    if shown.len() < 2 || !group.active.is_some_and(|a| shown.contains(&a)) {
        shown = group.active.into_iter().collect();
    }
    if shown.is_empty() {
        p.rect(r, p.scheme_background);
        ui.hit(r, Target::Tabs(g));
        if alone {
            welcome(p, app, r);
        }
        return;
    }
    let width = (r.w / shown.len() as f32).floor();
    let last = shown.len() - 1;
    for (i, v) in shown.iter().enumerate() {
        let mut part = if i == last { r } else { r.cut_left(width) };
        if free {
            // Text in the middle of the screen.
            p.rect(part, text::scheme_of(app, *v).background());
            let wide = (app.view(*v).measure().em() * 100.0).min(part.w);
            part = part.center(wide, part.h);
        }
        let look = Look { focused: focus == Some(*v), minimap, filled: true };
        text::draw(ui, p, app, ui.window, *v, part, look);
        if i > 0 {
            p.rect(
                Rect::new(part.x, part.y, 1.0, part.h),
                app.prefs.scheme(&app.view(*v).settings).foreground().fade(0.15),
            );
        }
    }
}

/// Room for the icon of the file, with a gap of ten points on both sides to move
/// the window by.
pub const FILE_ICON: f32 = 34.0;

pub fn shows_file_icon(app: &App) -> bool {
    app.prefs.global().bool("show_file_icon", true)
}

/// The icon after the buttons of the window that can be dragged to other apps
/// as the file. It is faint if there is no file yet, and paler than usual if the
/// file on the disk is not what the tab shows.
pub fn own_file(ui: &mut Ui, p: &mut Painter, app: &App) {
    let (height, x) = ui.title_bar;
    if height <= 0.0 || x + FILE_ICON > ui.size.0 || !shows_file_icon(app) {
        return;
    }
    let view = app.window(ui.window).and_then(|w| w.active_view());
    let buffer = view.map(|v| app.buffer(v));
    let file = buffer.filter(|b| !b.missing).and_then(|b| b.file.clone());
    let area = Rect::new(x + 6.0, 0.0, FILE_ICON - 16.0, height);
    let back = ui.title_color();
    let front = if back.brightness() < 0.5 { Color::WHITE } else { Color::BLACK };
    let strength = match (&file, buffer) {
        (None, _) => 0.15,
        (_, Some(b)) if b.is_dirty() => 0.3,
        _ if p.hovered(area) => 0.85,
        _ => 0.55,
    };
    paint::page(p, area, front.fade(strength).over(back));
    if let Some(file) = file {
        ui.hit(area, Target::FileIcon(file));
    }
}

/// Says what to do in a window without files.
fn welcome(p: &mut Painter, app: &App, r: Rect) {
    let open = if cfg!(target_os = "macos") { "prompt_open" } else { "prompt_open_file" };
    // The keys are those of the user, who may have none for this.
    let with = |command: &str| {
        let keys = app.prefs.keymap.keys_for(command, &Value::Null);
        keys.map_or(String::new(), |k| format!(" with {k}"))
    };
    let lines = [
        (28.0, true, 0.75, 44.0, "Remex".to_owned()),
        (13.0, false, 0.6, 22.0, "A small, fast text editor.".to_owned()),
        (13.0, false, 0.0, 20.0, String::new()),
        (13.0, false, 0.45, 22.0, format!("Create a new file{}", with("new_file"))),
        (13.0, false, 0.45, 22.0, format!("Open an existing one{}, or drag and drop it here", with(open))),
    ];
    let lines = lines.map(|(size, bold, strength, height, text)| {
        let font = p.backend.font(&FontSpec { family: String::new(), size, bold, italic: false });
        (font, strength, height, p.text_width(font, &text), text)
    });
    let wide = lines.iter().map(|l| l.3).fold(0.0, f32::max);
    let mut place = r.center(wide, lines.iter().map(|l| l.2).sum());
    if place.w + 40.0 > r.w || place.h + 40.0 > r.h {
        return;
    }
    let color = app.prefs.scheme(&app.prefs.global()).foreground();
    for (font, strength, height, width, text) in lines {
        let row = place.cut_top(height);
        p.text(font, &text, row.x + (row.w - width) / 2.0, p.baseline(font, row), color.fade(strength));
    }
}

fn tabs(ui: &mut Ui, p: &mut Painter, app: &mut App, g: usize, r: Rect, is_active: bool, lead: f32) {
    ui.hit(r, Target::Tabs(g));
    let window = app.window(ui.window).expect("checked by the caller");
    let group = window.groups[g].clone();
    let list: Vec<ViewId> = group.tabs.iter().chain(&group.transient).copied().collect();
    let prefs = app.prefs.global();
    let close = prefs.bool("show_tab_close_buttons", true);
    let highlight = prefs.bool("highlight_modified_tabs", false);
    p.node("tabset_control", Attrs::default(), g as u64, r, |p, set| {
        let overlap = set.num("tab_overlap").unwrap_or(0.0);
        let widest = set.num("tab_width").unwrap_or(200.0);
        let narrowest = set.num("tab_min_width").unwrap_or(60.0);
        let [left, top, ..] = set.margin("content_margin");
        // Some room always stays free to move the window.
        let free = if ui.title_bar.0 > 0.0 && r.y < ui.title_bar.0 { 32.0 } else { 0.0 };
        // The buttons of the window may be at the right as well.
        let last = free > 0.0 && r.right() > ui.size.0 - 1.0;
        let free = free + if last { ui.controls.room().1 } else { 0.0 };
        let strip = r.inset([left.max(lead), top.min(8.0), free, 0.0]);
        // Sizes first: a tab is as wide as its name if there is room.
        let sample = p.props("tab_control", Attrs::default());
        let margin = sample.margin("content_margin");
        p.path.push(remex_theme::Node { class: "tab_control", attrs: Attrs::default() });
        let label_props = p.props("tab_label", Attrs::default());
        let close_size = button_size(&p.props("tab_close_button", Attrs::default()), 16.0);
        p.path.pop();
        let font = p.font(&label_props, 12.0);
        let names: Vec<String> = list.iter().map(|v| app.buffer(*v).title()).collect();
        let extra = margin[0] + margin[2] + if close { close_size.0 + 4.0 } else { 0.0 } + overlap;
        let mut widths: Vec<f32> = names
            .iter()
            .map(|n| (p.text_width(font, n) + extra).clamp(narrowest, widest.max(narrowest)).ceil())
            .collect();
        let total = |w: &[f32]| w.iter().map(|w| w - overlap).sum::<f32>() + overlap;
        let sum = total(&widths);
        if sum > strip.w && !widths.is_empty() {
            let shrink = strip.w / sum;
            widths.iter_mut().for_each(|w| *w = (*w * shrink).max(narrowest.max(70.0)).floor());
        }
        // Scroll to the active tab when it changes.
        let room = (total(&widths) - strip.w).max(0.0);
        if ui.tab_shown[g] != group.active {
            ui.tab_shown[g] = group.active;
            if let Some(i) = group.active.and_then(|a| list.iter().position(|v| *v == a)) {
                let x: f32 = widths[..i].iter().map(|w| w - overlap).sum();
                // The start matters more if the whole tab does not fit.
                ui.tab_scroll[g] = ui.tab_scroll[g].max(x + widths[i] - strip.w).min(x).max(0.0);
            }
        }
        ui.tab_scroll[g] = ui.tab_scroll[g].clamp(0.0, room);
        let row = TabRow {
            bar: r,
            strip,
            overlap,
            movable: group.tabs.len(),
            tabs: list.iter().copied().zip(widths.iter().copied()).collect(),
        };
        let dragged = ui.dragged_tab().filter(|d| d.moved);
        let mut x = 0.0;
        let mut places = Vec::new();
        for (v, w) in &row.tabs {
            let mut at = x;
            if let (Some(d), Some(m)) = (dragged.filter(|d| d.view == *v), ui.mouse) {
                // This one stays at the mouse, and the others make room.
                at = row.position(m.0 - d.grab.0, ui.tab_scroll[g], *w);
                ui.tab_slides.insert(*v, at);
            } else if let Some(now) = ui.tab_slides.get_mut(v) {
                let there = p.animations.slide(now, x);
                at = *now;
                if there && dragged.is_none() {
                    ui.tab_slides.remove(v);
                }
            }
            places.push(Rect::new(strip.x - ui.tab_scroll[g] + at, strip.y, *w, strip.h));
            x += w - overlap;
        }
        ui.tab_rows.push(row);
        let selected = |v: &ViewId| group.selected.contains(v) || group.active == Some(*v);
        let hovered =
            places.iter().position(|r| p.hovered(r.inset([overlap / 2.0, 0.0, overlap / 2.0, 0.0])));
        // Selected tabs lie on top of the others.
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by_key(|i| (selected(&list[*i]), dragged.is_some_and(|d| d.view == list[*i])));
        p.clipped(strip, |p| {
            for i in order {
                let v = list[i];
                let b = app.buffer(v);
                let before = |k: usize| i.checked_sub(k).map(|k| list[k]);
                let sheet = remex_theme::Attrs::brightness(text::scheme_of(app, v).background());
                let dirty = b.is_dirty() && !b.scratch;
                let transient = group.transient == Some(v);
                let attrs = sheet
                    .with(Attrs::SELECTED, selected(&v))
                    .with(Attrs::HIGHLIGHTED, is_active && group.active == Some(v))
                    .with(Attrs::HOVER, hovered == Some(i))
                    .with(Attrs::DIRTY, dirty)
                    .with(Attrs::TRANSIENT, transient)
                    .with(Attrs::LEFT, i == 0)
                    .with(Attrs::RIGHT, i + 1 == list.len())
                    .with(Attrs::LEFT_OF_SELECTED, list.get(i + 1).is_some_and(selected))
                    .with(Attrs::RIGHT_OF_SELECTED, before(1).is_some_and(|v| selected(&v)))
                    .with(Attrs::LEFT_OF_HOVER, hovered == Some(i + 1))
                    .with(Attrs::RIGHT_OF_HOVER, hovered.is_some_and(|h| h + 1 == i));
                let place = places[i];
                let missing = b.file.as_ref().is_some_and(|_| b.missing);
                let area = place.inset([overlap / 2.0, 0.0, overlap / 2.0, 0.0]).intersect(&strip);
                ui.hit(area, Target::Tab(g, v));
                let before = p.scheme_background;
                p.scheme_background = text::scheme_of(app, v).background();
                p.node("tab_control", attrs, v.0, place, |p, props| {
                    let mut inner = place.inset(props.margin("content_margin"));
                    if close || dirty {
                        let side = inner.cut_right(close_size.0);
                        inner.w -= 4.0;
                        let c = side.center(close_size.0, close_size.1);
                        let over = p.hovered(c);
                        let show_dot = dirty && !over;
                        if show_dot {
                            let a = Attrs::DIRTY;
                            p.icon("tab_close_button", a, 1, c, paint::dot);
                        } else if hovered == Some(i) || selected(&v) {
                            let a = Attrs::default().with(Attrs::HOVER, over);
                            p.icon("tab_close_button", a, 1, c, paint::cross);
                        }
                        ui.hit(c.intersect(&strip), Target::TabClose(v));
                    }
                    let a = Attrs::default().with(Attrs::TRANSIENT, transient).with(Attrs::DELETED, missing);
                    let label = p.props("tab_label", a);
                    let font = p.font(&label, 12.0);
                    let mut color = p.text_color(&label);
                    if highlight && dirty {
                        color = label.color("highlight_color").unwrap_or(color);
                    }
                    p.label(font, &names[i], inner, color);
                });
                p.scheme_background = before;
            }
        });
    });
}

// Side bar

pub fn side_bar(ui: &mut Ui, p: &mut Painter, app: &mut App, r: Rect) {
    ui.hit(r, Target::SideBar);
    let Some(window) = app.window(ui.window) else { return };
    let rows = window.side_bar.rows();
    let selected = window.side_bar.selected.clone();
    let focused = window.focus == Focus::SideBar && window.overlay.is_none() && ui.key;
    let mut scroll = window.side_bar.scroll;
    let bold = app.prefs.global().bool("bold_folder_labels", false);
    let open = window.active_view().and_then(|v| app.buffer(v).file.clone());
    let dirty: Vec<_> =
        app.buffers.values().filter(|b| b.is_dirty()).filter_map(|b| b.file.clone()).collect();
    p.node("sidebar_container", Attrs::default(), 0, r, |p, props| {
        let title = ui.title_bar.0;
        let inner = r.inset([0.0, title, 0.0, 0.0]).inset(props.margin("content_margin"));
        p.node("sidebar_tree", Attrs::default(), 0, inner, |p, tree| {
            let pad = tree.size("row_padding").unwrap_or([8.0, 3.0]);
            let indent = tree.num("indent").unwrap_or(14.0);
            let offset = tree.num("indent_offset").unwrap_or(12.0);
            let top_level = tree.bool("indent_top_level", false);
            let heading = p.props("sidebar_heading", Attrs::default());
            let heading_font = p.font(&heading, 11.0);
            p.path.push(remex_theme::Node { class: "tree_row", attrs: Attrs::default() });
            let label = p.props("sidebar_label", Attrs::default());
            p.path.pop();
            let font = p.font(&label, 12.0);
            let m = p.backend.metrics(font);
            let h = (m.ascent + m.descent + pad[1] * 2.0).round().max(16.0);
            let content = f64::from(h) * (rows.len() + 1) as f64 + 8.0;
            let max = (content - f64::from(inner.h)).max(0.0);
            if scroll >= SHARE {
                scroll = (scroll - SHARE) * max;
            }
            // Bring rows chosen with the keyboard into view.
            if focused && let Some(i) = rows.iter().position(|r| Some(&r.path) == selected.as_ref()) {
                let y = f64::from(h) * (i + 1) as f64;
                let is_new = ui.side_shown != selected;
                if is_new || p.mouse.is_none_or(|m| !r.contains(m)) {
                    scroll = scroll.max(y + f64::from(h) - f64::from(inner.h)).min(y);
                }
            }
            ui.side_shown.clone_from(&selected);
            scroll = scroll.clamp(0.0, max);
            p.clipped(inner, |p| {
                let y0 = inner.y - scroll as f32;
                let title = if rows.is_empty() { "NO FOLDERS" } else { "FOLDERS" };
                let place = Rect::new(inner.x + pad[0], y0, inner.w - pad[0] * 2.0, h);
                let color = p.text_color(&heading);
                p.label(heading_font, title, place, color);
                let first = ((scroll as f32 / h) as usize).saturating_sub(1);
                let count = (inner.h / h) as usize + 3;
                for (i, row) in rows.iter().enumerate().skip(first).take(count) {
                    let place = Rect::new(inner.x, y0 + (i + 1) as f32 * h, inner.w, h);
                    let is_selected = selected.as_ref() == Some(&row.path) && (focused || row.is_dir)
                        || (!row.is_dir && open.as_ref() == Some(&row.path));
                    let hover = p.hovered(place);
                    let attrs = Attrs::SELECTABLE
                        .with(Attrs::SELECTED, is_selected)
                        .with(Attrs::HOVER, hover)
                        .with(Attrs::HIGHLIGHTED, focused && is_selected)
                        .with(Attrs::EXPANDABLE, row.is_dir)
                        .with(Attrs::EXPANDED, row.expanded);
                    ui.hit(place.intersect(&p.clip()), Target::SideRow(row.path.clone(), row.is_dir));
                    p.node("tree_row", attrs, i as u64, place, |p, _| {
                        let depth = row.depth + usize::from(top_level);
                        let mut c = place.inset([pad[0] + depth as f32 * indent, 0.0, pad[0], 0.0]);
                        let arrow = c.cut_left(offset.max(12.0));
                        if row.is_dir {
                            let a = Attrs::default()
                                .with(Attrs::EXPANDED, row.expanded)
                                .with(Attrs::HOVER, hover);
                            let draw = if row.expanded { paint::chevron_down } else { paint::chevron_right };
                            p.icon("disclosure_button_control", a, 0, arrow, draw);
                        }
                        let icon = c.cut_left(18.0);
                        if row.is_dir {
                            let a = Attrs::default().with(Attrs::EXPANDED, row.expanded);
                            p.icon("icon_folder", a, 1, icon, paint::folder);
                        } else {
                            file_icon(p, app, &row.name, icon);
                        }
                        c.cut_left(4.0);
                        p.node("file_system_entry", Attrs::default(), 2, c, |p, _| {
                            let own = p.props("sidebar_label", attrs);
                            let font = match bold && row.is_root {
                                true => p.backend.font(&FontSpec {
                                    family: String::new(),
                                    size: own.num("font.size").unwrap_or(12.0),
                                    bold: true,
                                    italic: false,
                                }),
                                false => p.font(&own, 12.0),
                            };
                            let color = p.text_color(&own);
                            let end = p.label(font, &row.name, c, color);
                            if dirty.contains(&row.path) {
                                paint::dot(p, Rect::new(end + 6.0, c.y, 8.0, c.h), color.fade(0.6));
                            }
                        });
                    });
                }
            });
            if max > 0.0 {
                let track = Rect::new(r.right() - 9.0, inner.y, 9.0, inner.h);
                let size = (f64::from(inner.h) / content * f64::from(inner.h)).max(28.0) as f32;
                let at = (scroll / max) as f32 * (inner.h - size);
                let thumb = Rect::new(track.x, track.y + at, 9.0, size);
                let dark = p.scheme_background.brightness() < 0.5;
                ui.scroll_bar(p, Target::SideScroll, track, thumb, dark, scroll as f32);
            }
        });
    });
    if let Some(w) = app.window_mut(ui.window) {
        w.side_bar.scroll = scroll;
    }
    // Above the rows, which may be scrolled up to there.
    ui.hit(Rect::new(r.x, r.y, r.w, ui.title_bar.0), Target::TitleBar);
    ui.hit(Rect::new(r.right() - 3.0, r.y, 6.0, r.h), Target::SideEdge);
}

/// The icon a theme has for a type of file.
fn file_icon(p: &mut Painter, app: &App, name: &str, r: Rect) {
    let mut found = None;
    if let Some(s) = app.prefs.syntaxes.by_file_name(name) {
        // `source.rust` may have `file_type_rust` or `file_type_source`.
        let mut names: Vec<String> = Vec::new();
        for part in s.scope.rsplit('.') {
            names.push(format!("file_type_{part}"));
        }
        let theme = p.theme.name.rsplit_once('/').map_or(String::new(), |t| t.0.to_owned());
        for n in names {
            for path in [format!("{theme}/icons/{n}.png"), format!("Packages/Theme - Default/icons/{n}.png")]
            {
                if app.prefs.packages.read(&path.replace(".png", "@2x.png")).is_some() {
                    found = Some(path);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
    }
    let props = p.props("icon_file_type", Attrs::default());
    let layer = props.layers.first();
    let opacity = layer.map_or(1.0, |l| l.opacity.target);
    let color = layer.and_then(|l| l.tint).or(props.color("color")).unwrap_or(Color::WHITE).fade(opacity);
    match found {
        Some(path) => p.image(&path, r, color),
        None => paint::file(p, r, color),
    }
}

// Status bar

fn describe_selection(app: &App, v: ViewId) -> String {
    let (view, b) = (app.view(v), app.buffer(v));
    let s = &view.selection;
    let rope = &b.rope;
    if s.len() > 1 {
        let chars = s.iter().take(10_000).map(|r| r.len()).sum::<usize>();
        let kind = if chars > 0 { "selection regions" } else { "cursors" };
        return format!("{} {kind}", s.len());
    }
    let r = s.first();
    let line = rope.byte_to_line(r.b);
    if r.is_empty() {
        let start = rope.line_to_byte(line);
        // Very long lines are counted in bytes.
        let column =
            if r.b - start < 100_000 { rope.text_lossless(start..r.b).chars().count() } else { r.b - start };
        return format!("Line {}, Column {}", group_digits(line + 1), column + 1);
    }
    let lines = rope.byte_to_line(r.end()) - rope.byte_to_line(r.begin());
    let chars = if r.len() < 1 << 20 { rope.text_lossless(r.range()).chars().count() } else { r.len() };
    let unit = if chars == 1 { "character" } else { "characters" };
    match lines {
        0 => format!("{chars} {unit} selected"),
        n => format!("{} lines, {} {unit} selected", group_digits(n + 1), group_digits(chars)),
    }
}

/// Large numbers are hard to read without separators.
pub fn group_digits(n: usize) -> String {
    let text = n.to_string();
    if text.len() < 6 {
        return text;
    }
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn status_bar(ui: &mut Ui, p: &mut Painter, app: &mut App, r: Rect) {
    ui.hit(r, Target::Nothing);
    let Some(window) = app.window(ui.window) else { return };
    let prefs = app.prefs.global();
    let text = window.active_view().filter(|v| !app.is_page(*v));
    // Messages disappear after some seconds.
    const SHOWN: Duration = Duration::from_secs(4);
    let message = window.message.clone().filter(|m| m.1.elapsed() < SHOWN && !m.0.is_empty());
    let mut left: Vec<String> = Vec::new();
    match &message {
        Some((m, at)) => {
            ui.wake_in(SHOWN - at.elapsed() + Duration::from_millis(5));
            left.push(m.clone());
        }
        None => {
            if let Some(v) = text {
                if prefs.str("show_line_column") != Some("disabled") {
                    left.push(describe_selection(app, v));
                }
                left.extend(app.view(v).status.values().filter(|s| !s.is_empty()).cloned());
            }
        }
    }
    left.extend(window.status.values().filter(|s| !s.is_empty()).cloned());
    if app.macros.recording {
        left.push("Recording macro".into());
    }
    let mut right: Vec<(String, &'static str, Value)> = Vec::new();
    if let Some(v) = text {
        let b = app.buffer(v);
        if let Some(h) = &b.huge {
            let done = h.progress();
            let size = b.rope.len() as f64 / (1u64 << 30) as f64;
            let saving = b.saving.as_ref().map(|s| s.done.load(Ordering::Relaxed));
            let state = if let Some(n) = saving {
                format!("Saving {:.0} %", n as f64 * 100.0 / b.rope.len().max(1) as f64)
            } else if done < 1.0 {
                format!("Indexing {:.0} %", done * 100.0)
            } else {
                "On disk".into()
            };
            right.push((format!("{state}, {size:.1} GB"), "noop", Value::Null));
            if done < 1.0 || saving.is_some() {
                ui.wake_in(Duration::from_millis(200));
            }
        }
        let menu = |name: &str| args(&[("menu", name.into())]);
        if prefs.bool("show_encoding", false) {
            right.push((b.encoding.name().to_owned(), "show_menu", menu("Encoding")));
        }
        if prefs.bool("show_line_endings", false) {
            right.push((b.line_ending.name().to_owned(), "show_menu", menu("Line Endings")));
        }
        if prefs.bool("show_indentation", true) {
            let o = &app.view(v).options;
            let text = if o.spaces {
                format!("Spaces: {}", o.tab_size)
            } else {
                format!("Tab Size: {}", o.tab_size)
            };
            right.push((text, "show_menu", menu("Indentation")));
        }
        if prefs.bool("show_syntax", true) {
            let path = b.syntax();
            let name = app.prefs.syntaxes.by_path(path).map_or("Plain Text", |s| &s.name[..]);
            right.push((name.to_owned(), "select_syntax", Value::Null));
        }
    }
    let side = window.side_bar_visible;
    let plugins = app.plugins.status.clone();
    p.node("status_bar", Attrs::default(), 0, r, |p, props| {
        let mut c = r.inset(props.margin("content_margin"));
        (c.y, c.h) = (r.y, r.h);
        let toggle = c.cut_left(22.0);
        let hover = p.hovered(toggle);
        p.icon("sidebar_button_control", Attrs::default().with(Attrs::HOVER, hover), 0, toggle, |p, r, c| {
            let r = r.center(13.0, 10.0);
            p.outline(r, c, 1.5, 1.0);
            p.rect(Rect::new(r.x + 4.0, r.y, 1.0, r.h), c);
        });
        ui.hit(toggle, Target::Command("toggle_side_bar", Value::Null));
        let _ = side;
        c.cut_left(6.0);
        let label = p.props("label_control", Attrs::default());
        let font = p.font(&label, 11.5);
        let color = p.text_color(&label);
        for (i, (text, command, args)) in right.into_iter().rev().enumerate() {
            let w = p.text_width(font, &text) + 20.0;
            let place = c.cut_right(w.ceil());
            let on = p.hovered(place) && command != "noop";
            if on {
                p.rect(place, color.with_alpha(0.1));
            }
            p.path.push(remex_theme::Node {
                class: "status_button",
                attrs: Attrs::default().with(Attrs::HOVER, on),
            });
            p.label(font, &text, place.inset([10.0, 0.0, 0.0, 0.0]), color);
            p.path.pop();
            ui.hit(place, Target::Command(command, args));
            let _ = i;
        }
        if let Some(text) = plugins {
            let w = p.text_width(font, &text) + 16.0;
            let place = c.cut_right(w.ceil());
            p.label(font, &text, place.inset([8.0, 0.0, 0.0, 0.0]), color);
        }
        p.label(font, &left.join(", "), c, color);
    });
}
