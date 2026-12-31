//! Drives the interface with the mouse, without a screen.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::{Value, json};
use remex_editor::context::KeyPress;
use remex_editor::keymap::{Key, mods};
use remex_editor::view::region_flags as rf;
use remex_editor::{App, Effect, Region, ViewId};
use remex_theme::Image;
use remex_ui::controls::{Control, Controls};
use remex_ui::scene::kind;
use remex_ui::{Backend, Button, Cursor, FontId, FontMetrics, FontSpec, Rect, Sprite, Ui, menu};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Every character is ten points wide, like the measure of the views.
struct Fonts;

impl Backend for Fonts {
    fn font(&self, _: &FontSpec) -> FontId {
        FontId(0)
    }
    fn metrics(&self, _: FontId) -> FontMetrics {
        FontMetrics { ascent: 10.0, descent: 3.0 }
    }
    fn advance(&self, _: FontId, cluster: &str) -> f32 {
        cluster.chars().count() as f32 * 10.0
    }
    fn glyph(&self, _: FontId, cluster: &str, _: f32, _: u8) -> Option<Sprite> {
        // The character is kept as the size so that tests can read it back.
        let c = cluster.chars().next()?;
        (c != ' ').then(|| Sprite { size: [c as u32 as f32 / 1000.0, 1.0], ..Sprite::default() })
    }
    fn image(&self, key: &str, _: &mut dyn FnMut() -> Option<Image>) -> Option<Sprite> {
        key.starts_with("data:").then(|| Sprite { size: [40.0, 30.0], ..Sprite::default() })
    }
    fn generation(&self) -> u64 {
        0
    }
}

struct Screen {
    t: Test,
    ui: Ui,
}

impl Screen {
    fn new(name: &str) -> Screen {
        let t = Test::new(name);
        let mut ui = Ui::new(t.w);
        ui.size = (1000.0, 700.0);
        Screen { t, ui }
    }

    fn draw(&mut self) {
        self.t.app.run_tasks();
        self.ui.draw(&mut self.t.app, &Fonts);
    }

    /// The text on the screen: each line with where it starts.
    fn lines(&mut self) -> Vec<(f32, f32, String)> {
        self.draw();
        let mut glyphs: Vec<_> = (self.ui.scene.instances.iter())
            .filter(|i| i.shape[2] == kind::GLYPH && i.color[3] > 0.0)
            .filter(|i| i.rect[0] >= i.clip[0] - 1.0 && i.rect[0] < i.clip[2] && i.rect[1] < i.clip[3])
            .map(|i| (i.rect[1], i.rect[0], char::from_u32((i.rect[2] * 1000.0).round() as u32).unwrap()))
            .collect();
        glyphs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut out: Vec<(f32, f32, String)> = Vec::new();
        let mut last = (f32::MIN, f32::MIN);
        for (y, x, c) in glyphs {
            let gap = x - last.1;
            if y != last.0 || gap > 25.0 {
                out.push((x, y, String::new()));
            } else if gap > 15.0 {
                out.last_mut().unwrap().2.push(' ');
            }
            out.last_mut().unwrap().2.push(c);
            last = (y, x);
        }
        out
    }

    #[track_caller]
    fn find(&mut self, text: &str) -> (f32, f32) {
        let lines = self.lines();
        let hit = lines.iter().find_map(|(x, y, l)| Some((x + l.find(text)? as f32 * 10.0 + 3.0, y - 3.0)));
        hit.unwrap_or_else(|| panic!("{text:?} is not on the screen: {lines:#?}"))
    }

    #[track_caller]
    fn sees(&mut self, text: &str) -> bool {
        self.lines().iter().any(|l| l.2.contains(text))
    }

    fn press(&mut self, at: (f32, f32), clicks: usize, held: u8) {
        self.draw();
        self.ui.mouse_down(&mut self.t.app, at, Button::Left, clicks, held);
    }

    fn drag(&mut self, to: (f32, f32)) {
        self.ui.mouse_move(&mut self.t.app, to);
        self.draw();
    }

    fn release(&mut self, at: (f32, f32)) {
        self.ui.mouse_up(&mut self.t.app, at, false);
        self.t.settle();
        self.draw();
    }

    fn click(&mut self, at: (f32, f32), clicks: usize, held: u8) {
        self.press(at, clicks, held);
        self.release(at);
    }

    #[track_caller]
    fn click_on(&mut self, text: &str) {
        let at = self.find(text);
        self.click(at, 1, 0);
    }
}

const ADD: u8 = if cfg!(target_os = "macos") { mods::SUPER } else { mods::CTRL };

#[test]
fn packages_map_the_mouse() {
    let mut s = Screen::new("ui-mousemap");
    let map = r#"[
        {"button": "button1", "count": 2, "modifiers": [], "press_command": "drag_select",
            "press_args": {"by": "lines"}, "command": "upper_case"},
        {"button": "button1", "modifiers": ["alt"], "press_command": "insert",
            "press_args": {"characters": "!"}},
        {"button": "button1", "modifiers": ["shift"], "command": "lower_case",
            "context": [{"key": "selector", "operand": "source.python"}]},
        {"button": "scroll_up", "modifiers": ["ctrl"], "command": "insert", "args": {"characters": "+"}}
    ]"#;
    s.t.file("Packages/User/Default.sublime-mousemap", map);
    s.t.file("Packages/User/Default (Other).sublime-mousemap", r#"[{"button": "button1"}]"#);
    s.t.app.reload_packages();
    let v = s.t.open("", "one two\nthree four\nfive");
    s.t.app.buffer_mut(v).name = "tab".into();
    let at = s.find("two");
    s.click(at, 1, 0);
    s.t.expect("one |two\nthree four\nfive");
    // The command comes when the button goes up.
    s.press(at, 2, 0);
    s.t.expect("«one two\n»three four\nfive");
    s.release(at);
    s.t.expect("«ONE TWO\n»three four\nfive");
    let at = s.find("four");
    s.click(at, 1, 0);
    s.click(at, 1, mods::ALT);
    s.t.expect("ONE TWO\nthree !|four\nfive");
    // Conditions that are not met leave the click as it is.
    s.t.app.set_syntax(v, "Packages/Text/Plain text.tmLanguage");
    let at = s.find("three");
    s.click(at, 1, mods::SHIFT);
    s.t.expect("ONE TWO\n«three !»four\nfive");
    s.ui.scroll(&mut s.t.app, at, 0.0, 9.0, mods::CTRL);
    s.t.expect("ONE TWO\n«three !»four\nfive");
    s.ui.scroll(&mut s.t.app, at, 0.0, 9.0, mods::CTRL);
    s.t.expect("ONE TWO\n+|four\nfive");
    // A command can take over what the mouse does, here one for whole words.
    let at = s.find("four");
    let event = format!(r#"{{"by": "words", "event": {{"x": {}, "y": {}}}}}"#, at.0, at.1);
    s.t.app.run("drag_select", &json::parse(&event).unwrap());
    s.draw();
    s.t.expect("ONE TWO\n+«four»\nfive");
}

#[test]
fn clicks_in_text() {
    let mut s = Screen::new("ui-clicks");
    let v = s.t.open("", "one two\nthree four\nfive");
    s.t.app.buffer_mut(v).name = "tab".into();
    let at = s.find("two");
    assert_eq!(s.ui.cursor(), Cursor::Arrow);
    s.click(at, 1, 0);
    assert_eq!(s.ui.cursor(), Cursor::Text);
    s.t.expect("one |two\nthree four\nfive");
    s.click(at, 2, 0);
    s.t.expect("one «two»\nthree four\nfive");
    let four = s.find("four");
    s.click(four, 1, ADD);
    s.click(four, 2, ADD);
    s.t.expect("one «two»\nthree «four»\nfive");
    s.click(four, 3, 0);
    s.t.expect("one two\n«three four\n»five");
    s.click(at, 1, 0);
    s.click(four, 1, mods::SHIFT);
    s.t.expect("one «two\nthree »four\nfive");
}

#[test]
fn drags_in_text() {
    let mut s = Screen::new("ui-drags");
    let v = s.t.open("", "one two\nthree four\nfive six");
    s.t.app.buffer_mut(v).name = "tab".into();
    let (from, to) = (s.find("two"), s.find("four"));
    s.press(from, 1, 0);
    s.drag(to);
    s.release(to);
    s.t.expect("one «two\nthree »four\nfive six");
    // Words grow in both directions.
    s.press(to, 2, 0);
    s.drag(from);
    s.release(from);
    s.t.expect("one «two\nthree four»\nfive six");
    // Columns.
    let (a, b) = (s.find("ne two"), s.find("ve six"));
    s.press(a, 1, mods::ALT);
    s.drag((b.0 + 10.0, b.1));
    s.release(b);
    s.t.expect("o«ne» two\nt«hr»ee four\nf«iv»e six");
    // Dragging selected text moves it.
    let at = s.find("three");
    s.click(at, 2, 0);
    let to = s.find("six");
    s.press((at.0 + 10.0, at.1), 1, 0);
    s.drag(to);
    s.release(to);
    s.t.expect("one two\n four\nfive «three»six");
    // Not if it leaves the text, or after escape.
    let at = s.find("three");
    s.press((at.0 + 10.0, at.1), 1, 0);
    s.drag(s.ui.size);
    s.release((s.ui.size.0 - 1.0, s.ui.size.1 - 1.0));
    s.t.expect("one two\n four\nfive «three»six");
    s.press((at.0 + 10.0, at.1), 1, 0);
    let to = s.find("one");
    s.drag(to);
    assert!(s.ui.cancel_drag(&mut s.t.app) && !s.ui.cancel_drag(&mut s.t.app));
    s.release(to);
    s.t.expect("one two\n four\nfive «three»six");
}

#[test]
fn numbers_and_minimap() {
    let mut s = Screen::new("ui-gutter");
    let text: String = (1..=500).map(|i| format!("line {i}\n")).collect();
    let v = s.t.open("", &text);
    assert!(s.sees("12") && !s.sees("line 499"));
    let at = s.find("line 3");
    s.click((at.0 - 30.0, at.1), 1, 0);
    assert_eq!(s.t.app.view(v).selection.first().range(), 14..21);
    s.ui.scroll(&mut s.t.app, at, 0.0, -400.0, 0);
    s.draw();
    assert!((s.t.app.view(v).scroll.1 - 400.0).abs() < 1.0);
    // The bottom of the minimap leads to the end.
    s.press((950.0, 640.0), 1, 0);
    s.drag((950.0, 5000.0));
    s.release((950.0, 5000.0));
    assert!(s.sees("501"), "{:?}", (s.t.app.view(v).scroll, s.t.app.view(v).max_scroll()));
}

/// The bars of the minimap, once nothing is left to do.
fn minimap(app: &mut remex_editor::App, ui: &mut Ui) -> Vec<([f32; 4], [f32; 4])> {
    let start = Instant::now();
    loop {
        app.run_tasks();
        ui.draw(app, &Fonts);
        let v = app.focused_view().unwrap();
        if !ui.is_moving() && app.buffer_mut(v).highlighter.is_done() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    let bars = ui.scene.instances.iter().filter(|i| i.rect[0] >= 890.0 && i.rect[3] < 2.0);
    bars.map(|i| (i.rect, i.color)).collect()
}

#[test]
fn the_minimap_follows_edits() {
    let mut s = Screen::new("ui-minimap");
    let text: String =
        (1..=400).map(|i| format!("fn f{i}(a: u8) {{\n    let x = \"{i}\"; // {i}\n}}\n")).collect();
    let v = s.t.open("Rust", &text);
    assert!(minimap(&mut s.t.app, &mut s.ui).len() > 500);
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for step in 0..120 {
        let len = s.t.app.buffer(v).rope.len();
        // Mostly in the part that is shown.
        let at = random(if step % 5 == 0 { len } else { len.min(8000) });
        let (app, w) = (&mut s.t.app, s.t.w);
        app.select(v, vec![Region::new(at, (at + random(40) * (step % 2)).min(len))]);
        let arg = |k: &str, t: &str| remex_config::json::parse(&format!("{{\"{k}\": \"{t}\"}}")).unwrap();
        match step % 10 {
            0 | 1 => app.run_in(Some(w), Some(v), "insert", &arg("characters", "x")),
            2 => app.run_in(Some(w), Some(v), "insert", &arg("characters", "\\n\\n")),
            3 => app.run_in(Some(w), Some(v), "insert", &arg("characters", "/*")),
            4 => app.run_in(Some(w), Some(v), "undo", &Value::Null),
            5 => app.run_in(Some(w), Some(v), "left_delete", &Value::Null),
            6 => app.run_in(Some(w), Some(v), "insert", &arg("characters", &"let y;\\n".repeat(150))),
            7 => app.run_in(Some(w), Some(v), "undo", &Value::Null),
            8 => app.run_in(Some(w), Some(v), "fold", &Value::Null),
            _ => app.run_in(Some(w), Some(v), "toggle_setting", &arg("setting", "word_wrap")),
        };
        // Frames in between see states that are not final.
        s.ui.draw(&mut s.t.app, &Fonts);
        if step % 3 == 0 {
            let kept = minimap(&mut s.t.app, &mut s.ui);
            let mut fresh = Ui::new(s.t.w);
            fresh.size = s.ui.size;
            let new = minimap(&mut s.t.app, &mut fresh);
            assert!(kept == new, "step {step}: {} bars, {} when drawn anew", kept.len(), new.len());
        }
    }
}

#[test]
fn tabs() {
    let mut s = Screen::new("ui-tabs");
    let a = s.t.file("alpha.txt", "aaa");
    let b = s.t.file("beta.txt", "bbb");
    s.t.app.open_file(s.t.w, &a, Default::default());
    s.t.app.open_file(s.t.w, &b, Default::default());
    s.t.settle();
    assert!(s.sees("bbb") && !s.sees("aaa"));
    s.click_on("alpha.txt");
    assert!(s.sees("aaa") && !s.sees("bbb"));
    let (from, to) = (s.find("alpha.txt"), s.find("beta.txt"));
    s.press(from, 1, 0);
    s.drag((to.0 + 90.0, to.1));
    s.release(to);
    assert!(s.find("alpha.txt").0 > s.find("beta.txt").0);
    s.click(s.ui.size.into_tab(), 2, 0);
    assert!(s.sees("untitled"), "{:#?}", s.lines());
    // The cross at the end of the tab.
    let at = s.find("beta.txt");
    s.ui.mouse_move(&mut s.t.app, at);
    s.click((at.0 + 90.0, at.1), 1, 0);
    assert!(!s.sees("beta.txt"));
}

#[test]
fn escape_puts_a_tab_back() {
    let mut s = Screen::new("ui-tab-escape");
    for name in ["alpha.txt", "beta.txt"] {
        let file = s.t.file(name, name);
        s.t.app.open_file(s.t.w, &file, Default::default());
    }
    s.t.settle();
    let first = |s: &Screen| s.t.app.window(s.t.w).unwrap().tabs().next() == s.t.app.focused_view();
    let (from, to) = (s.find("beta.txt"), s.find("alpha.txt"));
    s.press(from, 1, 0);
    s.drag((to.0 - 30.0, to.1));
    assert!(first(&s));
    assert!(s.ui.cancel_drag(&mut s.t.app) && !s.ui.cancel_drag(&mut s.t.app));
    s.release(to);
    assert!(!first(&s));
}

trait EmptyTab {
    fn into_tab(self) -> (f32, f32);
}

impl EmptyTab for (f32, f32) {
    /// A place in the tab bar without tabs.
    fn into_tab(self) -> (f32, f32) {
        (self.0 - 20.0, 10.0)
    }
}

#[test]
fn side_bar() {
    let mut s = Screen::new("ui-side");
    s.t.file("p/src/main.rs", "fn main() {}\n");
    s.t.file("p/readme.md", "# Hello\n");
    let folder = s.t.home.join("p");
    s.t.app.open_paths(s.t.w, &[folder], false);
    s.t.settle();
    s.t.w = s.t.app.active_window.unwrap();
    s.ui.window = s.t.w;
    if !s.sees("src") {
        s.click_on("p");
    }
    s.click_on("src");
    s.click_on("main.rs");
    assert!(s.sees("fn main"), "{:#?}", s.lines());
    let w = s.t.app.window(s.t.w).unwrap();
    assert!(w.groups[0].transient.is_some());
    // The edge can be dragged.
    let x = w.side_bar_width;
    s.press((x, 300.0), 1, 0);
    assert_eq!(s.ui.cursor(), Cursor::ResizeH);
    s.drag((x + 50.0, 300.0));
    s.release((x + 50.0, 300.0));
    assert_eq!(s.t.app.window(s.t.w).unwrap().side_bar_width, x + 50.0);
}

#[test]
fn palette() {
    let mut s = Screen::new("ui-palette");
    s.t.open("", "x");
    s.t.run("show_overlay", r#"{"overlay": "command_palette", "text": ""}"#);
    s.t.type_("upper");
    assert!(s.sees("UPPER CASE"), "{:#?}", s.lines());
    s.click_on("UPPER");
    s.draw();
    assert!(s.t.app.window(s.t.w).unwrap().overlay.is_none());
    // A click next to the list closes it.
    s.t.run("show_overlay", r#"{"overlay": "command_palette", "text": ""}"#);
    s.click((30.0, 600.0), 1, 0);
    assert!(s.t.app.window(s.t.w).unwrap().overlay.is_none());
}

#[test]
fn find_panel() {
    let mut s = Screen::new("ui-find");
    let v: ViewId = s.t.open("", "|cat dog cat");
    s.t.run("show_panel", r#"{"panel": "find", "reverse": false}"#);
    s.draw();
    s.t.type_("cat");
    s.click_on("Find All");
    assert_eq!(s.t.app.view(v).selection.len(), 2);
    s.t.run("show_panel", r#"{"panel": "replace", "reverse": false}"#);
    s.click_on("Replace with");
    s.t.type_("cow");
    assert!(s.sees("cow"));
    s.click_on("Replace All");
    assert_eq!(s.t.app.text(v), "cow dog cow");
}

#[test]
fn completions_and_popups() {
    let mut s = Screen::new("ui-complete");
    let v = s.t.open("Rust", "elephant elegant |");
    s.t.type_("ele");
    s.t.settle();
    if !s.t.app.completions.is_visible(v) {
        s.t.run("auto_complete", "");
        s.t.settle();
    }
    s.click_on("elegant");
    assert!(s.t.app.text(v).starts_with("elephant elegant ele"));
    let html = "<body><h1>Title</h1><p>Some <b>bold</b> text</p><a href='https://x.y'>link</a></body>";
    let popup = remex_editor::app::Popup {
        above: false,
        view: v,
        at: 0,
        html: html.into(),
        max_width: 300.0,
        max_height: 200.0,
        on_navigate: None,
        on_hide: None,
    };
    s.t.app.popup = Some(popup);
    assert!(s.sees("Title") && s.sees("Some bold text"));
    let at = s.find("link");
    s.ui.mouse_move(&mut s.t.app, at);
    assert_eq!(s.ui.cursor(), Cursor::Hand);
    s.click(at, 1, 0);
    let opened =
        |e: &remex_editor::Effect| matches!(e, remex_editor::Effect::OpenUrl(u) if u == "https://x.y");
    assert!(s.t.app.effects.iter().any(opened));
    // One about the call that is typed leaves the place below to completions.
    let popup = |s: &mut Screen, at: usize| {
        let popup = remex_editor::app::Popup {
            above: true,
            view: v,
            at,
            html: "Parameters".into(),
            max_width: 300.0,
            max_height: 200.0,
            on_navigate: None,
            on_hide: None,
        };
        s.t.app.popup = Some(popup);
        s.find("Parameters").1
    };
    let text = "\n".repeat(20) + "elephant\nele";
    s.t.app.set_text(v, &text);
    s.t.app.select(v, vec![Region::caret(text.len())]);
    let line = s.find("elephant").1;
    assert!(popup(&mut s, text.len()) < line);
    // In the first line there is no room for it.
    assert!(popup(&mut s, 0) > 0.0);
    // If they are above, as at the bottom of a window, it is below.
    s.ui.size.1 = line + 60.0;
    s.t.run("auto_complete", "");
    s.t.settle();
    assert!(s.t.app.completions.is_visible(v));
    // What a plugin says about the selected one is next to the list, and long
    // lines of code do not stick out.
    let selected = s.t.app.completions.shown[0].item.trigger.clone();
    s.t.app.completions.about =
        Some(format!("<div style='white-space: pre-wrap'>{}end</div>", "wide ".repeat(30)));
    let (place, about) = (s.find(&selected), s.find("wide wide"));
    assert!(about.0 > place.0 + 100.0);
    let lines = s.lines();
    let right = lines.iter().filter(|l| l.2.contains("wide")).map(|l| l.0 + l.2.len() as f32 * 10.0);
    let right = right.fold(0.0, f32::max);
    let glyphs = &s.ui.scene.instances;
    let w =
        |i: &&remex_ui::scene::Instance| i.shape[2] == kind::GLYPH && i.rect[2] == 'w' as u32 as f32 / 1000.0;
    let clip = glyphs.iter().filter(w).map(|i| i.clip[2]).fold(f32::MAX, f32::min);
    assert!(right <= clip + 11.0, "{right} {clip}");
    s.t.app.completions.about = None;
    let list = s.lines().iter().filter(|l| l.2.contains("elephant")).map(|l| l.1).fold(f32::MAX, f32::min);
    assert!(list < line, "the list is not above");
    assert!(popup(&mut s, text.len()) > line);
}

/// Only scopes that the color scheme knows change something.
#[test]
fn regions_color_the_text() {
    let mut s = Screen::new("ui-colors");
    s.t.file(
        "Packages/User/own.sublime-color-scheme",
        r##"{"globals": {"foreground": "#111111"}, "rules": [{"scope": "string", "foreground": "#ff0000"}]}"##,
    );
    s.t.app.reload_packages();
    let v = s.t.open("", "abc def ghi");
    s.t.app.view_mut(v).settings.set("color_scheme", "own.sublime-color-scheme".into());
    let color = |s: &mut Screen, letter: char| {
        s.draw();
        let is = |i: &&remex_ui::scene::Instance| {
            // The tab has the same letters above.
            let in_text = i.shape[2] == kind::GLYPH && i.rect[1] > 45.0;
            in_text && (i.rect[2] * 1000.0).round() as u32 == letter as u32
        };
        s.ui.scene.instances.iter().find(is).unwrap().color
    };
    let plain = color(&mut s, 'd');
    let set = |scope: &str, r: Region| remex_editor::view::RegionSet {
        regions: vec![r],
        scope: scope.into(),
        flags: rf::COLOR_TEXT | rf::DRAW_NO_FILL | rf::DRAW_NO_OUTLINE,
        ..Default::default()
    };
    let regions = &mut s.t.app.view_mut(v).regions;
    regions.insert("a".into(), set("string", Region::new(4, 7)));
    regions.insert("b".into(), set("no.such.scope", Region::new(8, 11)));
    let (before, inside, unknown) = (color(&mut s, 'c'), color(&mut s, 'd'), color(&mut s, 'g'));
    assert!(before == plain && unknown == plain && inside != plain);
    assert_eq!(color(&mut s, 'f'), inside);
}

#[test]
fn annotations_share_a_line() {
    let mut s = Screen::new("ui-annotations");
    let v = s.t.open("", "one\ntwo");
    for (key, at, text) in [("a", 1, "first <b>"), ("b", 3, "second"), ("c", 5, "other")] {
        let set = remex_editor::view::RegionSet {
            regions: vec![Region::caret(at)],
            annotations: vec![text.into()],
            ..Default::default()
        };
        s.t.app.view_mut(v).regions.insert(key.into(), set);
    }
    let (first, second, other) = (s.find("first <b>"), s.find("second"), s.find("other"));
    assert_eq!(first.1, second.1);
    assert!(second.0 + 60.0 < first.0 && first.1 < other.1, "{first:?} {second:?} {other:?}");
}

#[test]
fn phantoms() {
    use remex_editor::phantom::{Phantom, Place};
    let mut s = Screen::new("ui-phantoms");
    let text = (0..60).map(|i| format!("row{i:02} text\n")).collect::<String>();
    let v = s.t.open("", &format!("|{text}"));
    let clicked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = clicked.clone();
    let follow: remex_editor::phantom::Navigate =
        std::rc::Rc::new(move |_, id, href| log.borrow_mut().push((id, href.to_owned())));
    let phantom = |id: u64, at: usize, html: &str, place: Place| Phantom {
        id,
        key: "k".into(),
        region: Region::caret(at),
        html: html.into(),
        place,
        on_navigate: Some(follow.clone()),
        size: None,
        under: None,
    };
    let plain: Vec<(f32, f32)> = ["row01", "row02", "row03", "row04"].map(|r| s.find(r)).to_vec();
    let html = "<style>a { padding: 3px }</style><div>first</div><div>go <a href='there'>link</a></div>";
    let list = vec![
        phantom(1, 11 + 6, html, Place::Below),
        phantom(2, 33 + 3, "<b>hint</b>", Place::Inline),
        phantom(3, 11, "again", Place::Block),
    ];
    let rope = s.t.app.rope(v);
    s.t.app.view_mut(v).set_phantoms(&rope, "k", list);
    // Two phantoms of 24 and 44 points are below the second line.
    assert_eq!(s.find("row01"), plain[0]);
    let y = |s: &mut Screen, text: &str| s.find(text).1;
    assert_eq!(y(&mut s, "row02"), plain[1].1 + 68.0);
    let (row, first, again) = (s.find("row01"), s.find("first"), s.find("again"));
    assert_eq!((first.0 - row.0, again.0 - row.0), (60.0, 0.0));
    assert!(row.1 < again.1 && again.1 < first.1);
    // The one in the line moves what is after it.
    assert_eq!(y(&mut s, "hint"), plain[2].1 + 68.0);
    let view = s.t.app.view(v);
    assert_eq!([36, 37].map(|at| view.locate(&rope, at)), [(3, 30.0), (3, 30.0 + 49.0 + 10.0)]);
    // Clicks below them hit the right text, and links work.
    let at = s.find("row04");
    s.click(at, 1, 0);
    assert_eq!(s.t.app.view(v).selection.first().b, 44);
    let link = s.find("link");
    s.click(link, 1, 0);
    assert_eq!(*clicked.borrow(), [(1, "there".to_owned())]);
    // They follow the text, also when it is scrolled and folded.
    s.t.app.select(v, vec![Region::caret(0)]);
    s.t.keys("enter");
    assert_eq!(y(&mut s, "first"), first.1 + 20.0);
    s.t.app.view_mut(v).scroll_by(0.0, 60.0);
    assert_eq!(y(&mut s, "first"), first.1 - 40.0);
    let rope = s.t.app.rope(v);
    s.t.app.view_mut(v).fold(&rope, [5..30]);
    assert!(!s.sees("first") && s.sees("hint"));
    s.t.app.view_mut(v).unfold(&rope, &[5..30]);
    // What is on the screen stays in place when others are gone.
    s.t.app.view_mut(v).scroll_by(0.0, 200.0);
    let before = s.find("row20");
    s.t.app.view_mut(v).set_phantoms(&rope, "k", vec![]);
    assert_eq!(s.find("row20"), before);
    assert_eq!(s.t.app.view(v).content_height(), 62.0 * 20.0);
}

#[test]
fn phantoms_in_wrapped_lines() {
    use remex_editor::phantom::{Phantom, Place};
    let mut s = Screen::new("ui-phantoms-wrap");
    let v = s.t.open("", &format!("|{}\nnext\n", "word ".repeat(14).trim_end()));
    s.t.app.view_mut(v).settings.set("word_wrap", Value::Bool(true));
    let rope = s.t.app.rope(v);
    let (view, _) = s.t.app.both(v);
    view.settings_changed(&rope);
    let next = s.find("next").1;
    let hint = Phantom {
        id: 1,
        key: "k".into(),
        region: Region::caret(5),
        html: "a rather long hint".into(),
        place: Place::Inline,
        on_navigate: None,
        size: None,
        under: None,
    };
    s.t.app.view_mut(v).set_phantoms(&rope, "k", vec![hint]);
    assert_eq!(s.find("next").1, next + 20.0);
    s.t.app.view_mut(v).set_phantoms(&rope, "k", vec![]);
    assert_eq!(s.find("next").1, next);
}

#[test]
fn menus() {
    let mut s = Screen::new("ui-menus");
    let main = menu::load(&mut s.t.app, "Main");
    let names: Vec<&str> = main.iter().map(|m| &m.caption[..]).collect();
    assert!(names.contains(&"File") && names.contains(&"Goto"), "{names:?}");
    fn all<'a>(list: &'a [menu::MenuItem], out: &mut Vec<&'a menu::MenuItem>) {
        for m in list {
            out.push(m);
            all(&m.children, out);
        }
    }
    let mut items = vec![];
    all(&main, &mut items);
    assert!(items.iter().any(|m| m.caption == "Rust" && m.command == "set_file_type"));
    assert!(items.iter().all(|m| !m.command.starts_with('$')));
    let save = items.iter().find(|m| m.command == "save").unwrap();
    assert!(save.key.is_some());
    // Items for text go to the view with the focus.
    let v = s.t.open("", "«abc»");
    let upper = items.iter().find(|m| m.command == "upper_case").unwrap();
    menu::activate(&mut s.t.app, Some(s.t.w), upper);
    assert_eq!(s.t.app.text(v), "ABC");
    for name in ["Context", "Tab Context", "Side Bar", "Encoding", "Indentation", "Line Endings"] {
        assert!(!menu::load(&mut s.t.app, name).is_empty(), "{name}");
    }
    let _ = (Value::Null, Rect::default());
}

/// Frames wait for the display while something moves, and appear at once while
/// someone types.
#[test]
fn knows_what_scrolls() {
    let mut s = Screen::new("ui-scrolls");
    let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let v = s.t.open("", &text);
    s.draw();
    std::thread::sleep(Duration::from_millis(160));
    let quiet = |s: &mut Screen| {
        std::thread::sleep(Duration::from_millis(160));
        s.draw();
        assert!(!s.ui.is_scrolling());
    };
    quiet(&mut s);
    s.t.app.run_in(Some(s.t.w), None, "insert", &json::parse(r#"{"characters": "a"}"#).unwrap());
    s.draw();
    assert!(!s.ui.is_scrolling());
    // The wheel or a trackpad.
    s.ui.scroll(&mut s.t.app, (400.0, 300.0), 0.0, -7.0, 0);
    s.draw();
    assert!(s.ui.is_scrolling() && s.t.app.view(v).shown_y == 7.0);
    // Still for a moment, as the last frames are on their way.
    s.draw();
    assert!(s.ui.is_scrolling());
    quiet(&mut s);
    // Whatever else moves the text.
    s.t.app.view_mut(v).scroll_by(0.0, 50.0);
    s.draw();
    assert!(s.ui.is_scrolling());
    quiet(&mut s);
}

/// Rows that are cut off do not get clicks for what is below them.
#[test]
fn status_bar_below_a_long_side_bar() {
    let mut s = Screen::new("ui-side-long");
    for i in 0..80 {
        s.t.file(&format!("in/{i:02}.txt"), "text");
    }
    let folder = s.t.file("in/00.txt", "text").parent().unwrap().to_owned();
    s.t.app.add_folder(s.t.w, &folder);
    let mut row = 0.0;
    for step in 0..24 {
        let w = s.t.app.window_mut(s.t.w).unwrap();
        (w.side_bar_visible, w.side_bar.scroll) = (true, f64::from(step) + 40.0);
        s.draw();
        assert!(s.ui.is_side_bar((60.0, 670.0)));
        // The button at the left end, over its whole height.
        for y in [677.0, 681.0, 688.0, 698.0] {
            assert!(!s.ui.is_side_bar((14.0, y)), "{step}: {y}");
        }
        row = 677.0;
    }
    let tabs = s.t.app.windows[0].groups[0].tabs.len();
    s.ui.mouse_down(&mut s.t.app, (14.0, row + 8.0), Button::Left, 1, 0);
    s.ui.mouse_up(&mut s.t.app, (14.0, row + 8.0), false);
    let w = &s.t.app.windows[0];
    assert!(!w.side_bar_visible && w.groups[0].tabs.len() == tabs);
}

const REVEAL: &str = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Open Containing Folder" };

#[test]
fn menu_of_a_tab() {
    let mut s = Screen::new("ui-tab-menu");
    let on = |s: &mut Screen, caption: &str| {
        let menu = menu::load(&mut s.t.app, "Tab Context");
        !menu.iter().find(|m| m.caption == caption).unwrap_or_else(|| panic!("{caption}: {menu:?}")).disabled
    };
    // Without a file there is nothing to reveal.
    s.t.open("", "text");
    assert!(!on(&mut s, "Copy File Path") && !on(&mut s, REVEAL));
    assert!(!on(&mut s, "Reveal in Side Bar") && on(&mut s, "Close"));
    // The side bar only has files of its folders.
    let file = s.t.file("in/one.txt", "text");
    s.t.app.open_file(s.t.w, &file, Default::default());
    s.t.settle();
    assert!(on(&mut s, "Copy File Path") && on(&mut s, REVEAL));
    assert!(!on(&mut s, "Reveal in Side Bar"));
    s.t.app.add_folder(s.t.w, file.parent().unwrap());
    assert!(on(&mut s, "Reveal in Side Bar"));
    // A click on a tab counts more than what is selected in the side bar.
    let w = s.t.app.window_mut(s.t.w).unwrap();
    (w.side_bar_visible, w.focus) = (true, remex_editor::window::Focus::SideBar);
    w.side_bar.selected = Some(file.parent().unwrap().to_owned());
    let (x, y) = s.find("one.txt");
    let tab = if y < 30.0 { (x, y) } else { panic!("the tab comes first: {x} {y}") };
    s.ui.mouse_down(&mut s.t.app, tab, Button::Right, 1, 0);
    s.t.app.effects.clear();
    s.t.app.run_in(Some(s.t.w), None, "reveal_in_finder", &Value::Null);
    let shown = s.t.app.effects.iter().find_map(|e| match e {
        remex_editor::Effect::Reveal(p) => Some(p.clone()),
        _ => None,
    });
    assert_eq!(shown, Some(file));
    // A second tab shows the same text.
    let first = s.t.app.focused_view().unwrap();
    let menu = menu::load(&mut s.t.app, "Tab Context");
    let new = menu.iter().find(|m| m.caption == "New View into File").unwrap();
    menu::activate(&mut s.t.app, Some(s.t.w), new);
    let second = s.t.app.focused_view().unwrap();
    assert!(first != second && s.t.app.view(first).buffer == s.t.app.view(second).buffer);
    s.t.app.run_in(Some(s.t.w), None, "insert", &json::parse(r#"{"characters": "new "}"#).unwrap());
    assert_eq!(s.t.app.text(first), "new text");
    // Items without a name are left out.
    s.t.file("Packages/Tool/Tab Context.sublime-menu", r#"[{"command": "nobody_knows"}]"#);
    s.t.app.reload_packages();
    let menu = menu::load(&mut s.t.app, "Tab Context");
    assert!(menu.iter().all(|m| m.separator || !m.caption.is_empty()));
}

/// No item of a menu has a command that does not exist.
#[test]
fn menus_have_no_dead_items() {
    fn all(list: &[menu::MenuItem], out: &mut Vec<menu::MenuItem>) {
        for m in list {
            if !m.command.is_empty() {
                out.push(m.clone());
            }
            all(&m.children, out);
        }
    }
    let mut seen = vec![];
    for name in ["Main", "Context", "Tab Context", "Side Bar", "Side Bar Mount Point", "Widget Context"] {
        let mut s = Screen::new(&format!("ui-dead-{}", name.replace(' ', "-")));
        s.t.open("", "text|");
        let mut items = vec![];
        all(&menu::load(&mut s.t.app, name), &mut items);
        for m in items {
            // The app itself adds those for Python and for packages.
            let added = m.command.ends_with("_legacy_plugins") || m.command.starts_with("packages_");
            if added || m.command == "set_file_type" || seen.contains(&m.command) {
                continue;
            }
            seen.push(m.command.clone());
            if s.t.app.windows.is_empty() {
                s = Screen::new(&format!("ui-dead-{}", seen.len()));
            }
            s.t.open("", "text|");
            menu::activate(&mut s.t.app, Some(s.t.w), &m);
            s.t.app.effects.clear();
            let dead = s.t.app.console.iter().find(|l| l.starts_with("unknown command"));
            assert!(dead.is_none(), "{name}: {}: {dead:?}", m.caption);
        }
    }
    assert!(seen.len() > 100, "{}", seen.len());
}

#[test]
fn carets_blink_without_a_new_scene() {
    let mut s = Screen::new("blink");
    s.t.open("", "one| two| three");
    s.draw();
    let before = s.ui.scene.instances.clone();
    // The carets are hidden after a while.
    s.t.app.caret_moved = Instant::now() - Duration::from_millis(800);
    let next = s.ui.blink(&s.t.app).expect("nothing else is due");
    assert!(next < Duration::from_secs(1));
    let changed: Vec<_> = before.iter().zip(&s.ui.scene.instances).filter(|(a, b)| a != b).collect();
    assert_eq!(changed.len(), 2);
    assert!(changed.iter().all(|(a, b)| a.color[3] > 0.0 && b.color[3] == 0.0));
    // And come back as they were.
    s.t.app.caret_moved = Instant::now();
    s.ui.blink(&s.t.app);
    assert_eq!(before, s.ui.scene.instances);
}

#[test]
fn carets_can_leave_the_scene() {
    let mut s = Screen::new("lift");
    s.t.open("", "one| two| three");
    s.draw();
    let before = s.ui.scene.instances.clone();
    let carets = s.ui.lift_carets().expect("nothing covers them");
    let changed: Vec<_> = before.iter().zip(&s.ui.scene.instances).filter(|(a, b)| a != b).collect();
    assert_eq!((carets.len(), changed.len()), (2, 2));
    assert!(changed.iter().zip(&carets).all(|((a, b), c)| a == &c && b.color[3] == 0.0));
    for (after, visible) in [(100, true), (800, false), (1200, true), (40_000, true)] {
        s.t.app.caret_moved = Instant::now() - Duration::from_millis(after);
        let b = s.ui.blink_lifted(&s.t.app).expect("nothing else is due");
        assert_eq!((b.visible, b.next.is_some()), (visible, after < 30_000), "after {after} ms");
    }
    // They stay where something is above them.
    s.draw();
    let caret = before.iter().find(|i| **i == carets[0]).copied().unwrap();
    s.ui.scene.instances.push(caret);
    assert!(s.ui.lift_carets().is_none());
}

#[test]
fn an_empty_window_says_what_to_do() {
    let mut s = Screen::new("welcome");
    let key = |s: &Screen| s.t.app.prefs.keymap.keys_for("new_file", &Value::Null).unwrap();
    let text = format!("Create a new file with {}", key(&s));
    let (x, y) = s.find(&text);
    assert!((x - 3.0 + text.chars().count() as f32 * 5.0 - 500.0).abs() < 2.0 && (250.0..450.0).contains(&y));
    assert!(s.sees("drag and drop"));
    // There is no room for it in a small window.
    s.ui.size = (300.0, 700.0);
    assert!(!s.sees("Create"));
    s.ui.size = (1000.0, 700.0);
    s.t.open("", "text");
    assert!(!s.sees("Create"));
}

#[test]
fn tabs_share_the_title_bar() {
    let mut s = Screen::new("ui-title");
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = false;
    s.ui.title_bar = (28.0, 80.0);
    let file = s.t.file("tab.txt", "text");
    s.t.app.open_file(s.t.w, &file, Default::default());
    s.t.settle();
    // The tab is next to the buttons, and the text below follows at once.
    let (x, y) = s.find("tab.txt");
    assert!((114.0..144.0).contains(&x) && y < 28.0);
    assert!(s.find("text").1 < 28.0 + 25.0);
    assert!(!s.ui.is_title_bar((x, y)) && s.ui.is_title_bar((900.0, y)) && !s.ui.is_title_bar((900.0, 40.0)));
    // The side bar starts below the buttons, and tabs need no gap then.
    let w = s.t.app.window_mut(s.t.w).unwrap();
    (w.side_bar_visible, w.side_bar_width) = (true, 200.0);
    assert!(s.find("FOLDERS").1 > 28.0 && (200.0..230.0).contains(&s.find("tab.txt").0));
    assert!(s.ui.is_plain_title_bar((120.0, 10.0)));
    s.t.app.window_mut(s.t.w).unwrap().tabs_visible = false;
    assert!(s.find("text").1 > 28.0 && s.ui.is_plain_title_bar((900.0, 10.0)));
}

/// The icon of the file is between the buttons of the window and the tabs.
#[test]
fn the_file_has_an_icon_to_drag() {
    let mut s = Screen::new("ui-file-icon");
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = false;
    s.ui.title_bar = (28.0, 80.0);
    let icon = (95.0, 14.0);
    // Without a file the window can be moved from there.
    s.t.open("", "text");
    s.draw();
    assert!(s.ui.file_at(icon).is_none() && s.ui.is_title_bar(icon));
    let start = s.ui.first_tab();
    let file = s.t.file("one.txt", "text");
    s.t.app.open_file(s.t.w, &file, Default::default());
    s.t.settle();
    s.draw();
    assert_eq!(s.ui.file_at(icon), Some(file.clone()));
    assert!(!s.ui.is_title_bar(icon));
    // The gaps beside it move the window, and tabs do not jump.
    assert!([76.0, 85.0, 105.0, 113.0].iter().all(|x| s.ui.is_title_bar((*x, 14.0))));
    assert!(s.ui.first_tab() == start);
    // It is in the same place above the side bar.
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = true;
    s.draw();
    assert_eq!(s.ui.file_at(icon), Some(file.clone()));
    // Tabs follow a file that was moved.
    let new = file.with_file_name("two.txt");
    std::fs::rename(&file, &new).unwrap();
    s.t.app.follow_file(&file, &new);
    s.draw();
    assert_eq!(s.ui.file_at(icon), Some(new));
    // In full screen there is no title bar.
    s.ui.title_bar = (0.0, 0.0);
    s.draw();
    assert!(s.ui.file_at(icon).is_none());
    s.ui.title_bar = (28.0, 80.0);
    s.t.file("Packages/User/Preferences.sublime-settings", "{\"show_file_icon\": false}");
    s.t.app.reload_packages();
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = false;
    s.draw();
    assert!(s.ui.file_at(icon).is_none() && s.ui.first_tab() < start);
}

/// Runs every key binding and every command of the palette, and draws after
/// each of them, in windows of several sizes and with several contents.
#[test]
fn no_command_breaks_a_window() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/core/Default/");
    let list = |name: &str| {
        let text = std::fs::read_to_string(format!("{folder}{name}")).unwrap();
        remex_config::json::parse(&text).unwrap()
    };
    let mut commands: Vec<(String, Value)> = Vec::new();
    for name in ["Default.sublime-keymap", "Default (OSX).sublime-keymap", "Default.sublime-commands"] {
        for v in list(name).items() {
            let Some(command) = v.str("command") else { continue };
            let entry = (command.to_owned(), v.get("args").cloned().unwrap_or_default());
            if !commands.contains(&entry) {
                commands.push(entry);
            }
        }
    }
    assert!(commands.len() > 200);
    std::thread::scope(|threads| {
        for (i, size) in [(1000.0, 700.0), (320.0, 168.0), (90.0, 40.0)].into_iter().enumerate() {
            for content in ["nothing", "file", "split"] {
                let commands = &commands;
                threads.spawn(move || {
                    let new = |n: usize| {
                        let mut s = Screen::new(&format!("all-{i}-{content}-{n}"));
                        s.ui.title_bar = (28.0, 80.0);
                        s.ui.size = size;
                        if content != "nothing" {
                            s.t.open("Rust", "fn |main() {\n    let a = 1;\n}\n");
                        }
                        if content == "split" {
                            let w = s.t.app.window_mut(s.t.w).unwrap();
                            w.layout.cols = vec![0.0, 0.02, 1.0];
                            w.layout.cells = vec![[0, 0, 1, 1], [1, 0, 2, 1]];
                            w.groups.push(Default::default());
                        }
                        s.draw();
                        s
                    };
                    let mut s = new(0);
                    for (n, (command, args)) in commands.iter().enumerate() {
                        println!("{command} {args:?} with {content} at {size:?}");
                        s.t.app.run_in(Some(s.t.w), None, command, args);
                        if s.t.app.window(s.t.w).is_some() {
                            s.draw();
                            s.t.app.run_in(Some(s.t.w), None, "hide_overlay", &Value::Null);
                        }
                        // Go on in the same window while it is as it was.
                        let empty = s.t.app.window(s.t.w).map(|w| w.groups.iter().all(|g| g.tabs.is_empty()));
                        if empty != Some(content == "nothing") || n % 25 == 24 {
                            s = new(n + 1);
                        }
                    }
                });
            }
        }
    });
}

/// Opens files `tab0` and so on, each with its name as the text.
fn with_tabs(name: &str, count: usize) -> Screen {
    let mut s = Screen::new(name);
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = false;
    for i in 0..count {
        let file = s.t.file(&format!("tab{i}"), "x");
        s.t.app.open_file(s.t.w, &file, Default::default());
    }
    s.t.settle();
    s.draw();
    s
}

#[test]
fn tabs_scroll_from_everywhere() {
    let mut s = with_tabs("tab-scroll", 40);
    // The wheel moves the tabs evenly, whatever is below the mouse.
    s.ui.scroll(&mut s.t.app, (500.0, 15.0), 9999.0, 0.0, 0);
    s.draw();
    let mut last = s.ui.tabs_start();
    for _ in 0..60 {
        s.ui.scroll(&mut s.t.app, (500.0, 15.0), -7.0, 0.0, 0);
        s.draw();
        let x = s.ui.tabs_start();
        assert_eq!(x, last - 7.0);
        last = x;
    }
}

#[test]
fn a_dragged_tab_follows_the_mouse() {
    let mut s = with_tabs("tab-drag", 4);
    let order = |s: &Screen| -> Vec<String> {
        let w = s.t.app.window(s.t.w).unwrap();
        w.groups[0].tabs.iter().map(|v| s.t.app.buffer(*v).title()).collect()
    };
    let from = s.find("tab0");
    s.press(from, 1, 0);
    s.draw();
    let views = s.t.app.window(s.t.w).unwrap().groups[0].tabs.clone();
    let place = |s: &Screen, i: usize| s.ui.tab_place(views[i]).unwrap().x;
    let left = place(&s, 0);
    // Each step of the mouse is a step of the tab.
    for i in 1..30 {
        let dx = 10.0 * i as f32;
        s.drag((from.0 + dx, from.1));
        assert!((place(&s, 0) - left - dx).abs() < 1.0);
    }
    assert_eq!(order(&s)[0], "tab1");
    assert_ne!(order(&s)[3], "tab1");
    // The others do not jump, and arrive after a while.
    s.release((from.0 + 290.0, from.1));
    let start = Instant::now();
    while s.ui.is_moving() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
        s.draw();
    }
    let places: Vec<f32> = order(&s).iter().map(|n| s.find(n).0).collect();
    assert!(places.is_sorted() && (places[0] - from.0).abs() < 1.0);
    let gap = places[1] - places[0];
    assert!(places.windows(2).all(|p| (p[1] - p[0] - gap).abs() < 1.0), "{places:?}");
}

#[test]
fn a_tab_leaves_the_bar_and_comes_back() {
    let mut s = with_tabs("tab-out", 3);
    let from = s.find("tab1");
    s.press(from, 1, 0);
    s.drag((from.0 + 6.0, from.1 + 20.0));
    assert!(!s.ui.is_tab_out((from.0, 50.0)) && s.ui.is_tab_out((from.0, 200.0)));
    let d = s.ui.dragged_tab().unwrap();
    s.ui.release_tab();
    let other = s.t.app.move_tab_to_new_window(d.view, None);
    s.draw();
    assert!(!s.sees("tab1") && s.t.app.window(other).unwrap().has_only_a_tab());
    assert!(s.ui.accepts_tab((900.0, 10.0)) && !s.ui.accepts_tab((500.0, 300.0)));
    // Over the first tab it takes its place.
    s.ui.take_tab(&mut s.t.app, d.view, d.grab, (d.grab.0, 10.0));
    s.draw();
    assert_eq!(s.t.app.window(s.t.w).unwrap().groups[0].tabs[0], d.view);
    assert!(s.ui.tab_place(d.view).unwrap().x < 1.0);
    assert_eq!(s.t.app.window(other).unwrap().tabs().count(), 0);
}

/// Shows a document in a tab that fills the window.
fn page(name: &str, html: &str) -> (Screen, ViewId) {
    let mut s = Screen::new(name);
    let w = s.t.w;
    let v = s.t.app.new_page(w, "Page", html, false);
    s.draw();
    (s, v)
}

/// Rectangles of a color, from top to bottom.
fn boxes(s: &Screen, color: [f32; 3]) -> Vec<[f32; 4]> {
    let is = |c: &[f32; 4]| (0..3).all(|i| (c[i] - color[i]).abs() < 0.01);
    let mut all: Vec<_> = s.ui.scene.instances.iter().filter(|i| is(&i.color)).map(|i| i.rect).collect();
    all.sort_by(|a, b| a[1].total_cmp(&b[1]));
    all
}

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

#[test]
fn pages_scroll_and_have_links() {
    let rows: String = (0..100).map(|i| format!("<div>row{i:02}</div>")).collect();
    let html = format!(
        "<a href='https://x.y' title='where to'>out</a> <a href='subl:new_file {{\"a\": 1}}'>new</a>{rows}"
    );
    let (mut s, v) = page("ui-page", &html);
    assert!(s.sees("row00") && !s.sees("row99") && !s.sees("Line 1"));
    let at = s.find("out");
    s.ui.mouse_move(&mut s.t.app, at);
    assert_eq!(s.ui.cursor(), Cursor::Hand);
    assert!(!s.sees("where to"));
    std::thread::sleep(Duration::from_millis(550));
    assert!(s.sees("where to"));
    s.click(at, 1, 0);
    let opened =
        |e: &remex_editor::Effect| matches!(e, remex_editor::Effect::OpenUrl(u) if u == "https://x.y");
    assert!(s.t.app.effects.iter().any(opened));
    s.t.run("move_to", r#"{"to": "eof"}"#);
    for _ in 0..200 {
        s.draw();
        std::thread::sleep(Duration::from_millis(5));
        if s.sees("row99") {
            break;
        }
    }
    assert!(s.sees("row99") && !s.sees("row00"));
    s.t.run("move_to", r#"{"to": "bof"}"#);
    for _ in 0..200 {
        s.draw();
        std::thread::sleep(Duration::from_millis(5));
        if s.lines().iter().any(|l| l.2 == "out new" && l.1 - 3.0 == at.1) {
            break;
        }
    }
    s.click_on("new");
    assert_ne!(s.t.app.focused_view(), Some(v));
}

#[test]
fn page_layout() {
    let html = "<style>div { background-color: #f00; margin: 4px } .r { text-align: right }
        .c { text-align: center } .n { white-space: nowrap } .w { white-space: pre-wrap }</style>
        <div>left</div><div class=r>right</div><div class=c>mid</div>
        <div class=n>LONG</div><div class=w>a  b
 c</div>";
    let (mut s, _) = page("ui-layout", &html.replace("LONG", &"long ".repeat(40)));
    let bars = boxes(&s, RED);
    // What is too long goes beyond the others, which are as wide as the tab.
    assert!(bars.iter().all(|b| b[0] == 12.0 && b[2] == 976.0), "{bars:?}");
    // Margins of neighbors become one.
    assert_eq!(bars[1][1] - bars[0][1], 24.0);
    assert_eq!(bars[4][3], 40.0);
    assert_eq!(s.find("left").0, 15.0);
    assert_eq!(s.find("right").0, 988.0 - 50.0 + 3.0);
    assert_eq!(s.find("mid").0, 12.0 + (976.0 - 30.0) / 2.0 + 3.0);
    assert_eq!(s.find("b").0, 45.0);
    assert_eq!(s.find("c").0, 25.0);
}

#[test]
fn page_boxes() {
    let html = "<style>.b { display: inline-block; padding: 8px; background-color: #f00 }
        .m { position: relative; top: 6px; left: 20px; background-color: #00f }
        .p { background-color: #0f0; border-radius: 4px }</style>
        <body style='margin: 0'>text <span class=b>two<br>lines</span> end
        <div class=m>moved</div>
        <div style='border-left: 3px solid #f00'>side</div>
        <div><img src='data:x'> <img src='data:x' width=20> pic</div>
        <ul style='list-style-type: square'><li><p>item</p></li></ul></body>";
    let (mut s, _) = page("ui-boxes", html);
    // Boxes stand on the baseline of their last line.
    let (text, two, lines) = (s.find("text"), s.find("two"), s.find("lines"));
    assert_eq!((text.1, two.1), (lines.1, lines.1 - 20.0));
    let b = boxes(&s, RED)[0];
    assert_eq!((b[0], b[2], b[3]), (50.0, 66.0, 56.0));
    assert_eq!(s.find("end").0, 129.0);
    let (moved, side) = (s.find("moved"), s.find("side"));
    assert_eq!((moved.0, side.0), (23.0, 6.0));
    assert_eq!(side.1 - moved.1, 14.0);
    assert_eq!(boxes(&s, BLUE)[0][0], 20.0);
    assert_eq!(boxes(&s, RED)[1][2], 3.0);
    // Pictures as well; the second one keeps its shape.
    let pictures: Vec<_> = s.ui.scene.instances.iter().filter(|i| i.shape[2] == kind::IMAGE).collect();
    let size = |i: usize| (pictures[i].rect[2], pictures[i].rect[3]);
    assert_eq!((size(0), size(1)), ((40.0, 30.0), (20.0, 15.0)));
    let bottom = |i: usize| pictures[i].rect[1] + pictures[i].rect[3];
    assert_eq!(bottom(0), bottom(1));
    assert_eq!((s.find("▪").0, s.sees("▪ item")), (25.0, true));
}

#[test]
fn page_tables() {
    let html = "<style>td, th { padding: 5px; border: 1px solid #f00 } .r { text-align: right }
        tr.x { background-color: #00f }</style><body style='margin: 0'>
        <p style='margin: 0'>before</p>
        <table><thead><tr><th>n</th><th>name</th></tr></thead>
        <tr class=x><td class=r>1</td><td>some<br>thing</td></tr><tr><td>123</td></tr></table>after</body>";
    let (mut s, _) = page("ui-table", html);
    // Borders of neighbors are in the same place.
    let (n, name, one, some) = (s.find("n"), s.find("name"), s.find("1"), s.find("some"));
    assert_eq!((n.0, name.0), (6.0 + 10.0 + 3.0, 41.0 + 6.0 + 5.0 + 3.0));
    assert_eq!((one.0, one.1), (6.0 + 20.0 + 3.0, some.1));
    assert_eq!(s.find("thing").1 - some.1, 20.0);
    assert_eq!((name.1 - n.1, s.find("123").1 - one.1), (0.0, 20.0 + 20.0 + 11.0));
    assert!(s.find("after").1 > s.find("123").1 && s.find("before").1 < n.1);
    let blue = boxes(&s, BLUE);
    assert_eq!((blue.len(), blue[0][3], blue[1][2]), (2, 52.0, 62.0), "{blue:?}");

    // Long text shares the room, and long words get what they need.
    let word = "w".repeat(60);
    let html = format!(
        "<style>td {{ padding: 0 }}</style><body style='margin: 0'><table><td>ab</td><td>{word}</td>\
         <td>{}</td></table></body>",
        "long ".repeat(30)
    );
    let (mut s, _) = page("ui-table-wide", &html);
    assert!(s.sees(&word));
    let long = s.lines().iter().filter(|l| l.2.starts_with("long")).cloned().collect::<Vec<_>>();
    assert!(long.len() > 3 && long.iter().all(|l| l.0 == 620.0), "{long:?}");
    // Nothing breaks if tags are missing or there are too many.
    let html = "<table><tr><td>a</div></td></table></p><table></table><table><td><table><td><table><td>\
        <table><td>deep";
    let (mut s, _) = page("ui-table-bad", html);
    assert!(s.sees("a") && s.sees("deep"));
}

#[test]
fn page_lists_and_marks() {
    let html = "<style>.t { list-style-type: '☑' } img { max-width: 100% }</style><body style='margin: 0'>
        <ol start=9><li>nine</li><li>ten<ul><li>dot</li></ul><ol><li>in</li></ol></li><li class=t>done</li></ol>
        <div>x <del>old</del></div><img src='nothing' alt='a &amp; b'>
        <div style='padding-left: 980px'><img src='data:x'></div></body>";
    let (mut s, _) = page("ui-lists", html);
    for text in ["9. nine", "10. ten", "• dot", "1. in", "☑ done", "a & b"] {
        assert!(s.sees(text), "{text}: {:#?}", s.lines());
    }
    let old = s.find("old");
    let line = |i: &&remex_ui::scene::Instance| i.rect[2] == 30.0 && i.rect[3] == 1.0;
    let line = s.ui.scene.instances.iter().find(line).expect("goes through the text").rect;
    // Through the middle of small letters; `old` is just above the baseline.
    assert_eq!((line[0], line[1]), (20.0, old.1 - 1.0));
    let picture = s.ui.scene.instances.iter().find(|i| i.shape[2] == kind::IMAGE).unwrap();
    assert_eq!((picture.rect[2], picture.rect[3]), (20.0, 15.0));
}

#[test]
fn pages_show_elements() {
    let rows: String = (0..100).map(|i| format!("<div id=r{i}>row{i:02}</div>")).collect();
    let (mut s, v) = page("ui-anchors", &format!("<a href='#r50'>go</a>{rows}"));
    let place = |s: &mut Screen| {
        for _ in 0..200 {
            s.draw();
            let v = s.t.app.view(v);
            if v.shown_y == v.scroll.1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        s.t.app.view(v).scroll.1
    };
    s.click_on("go");
    assert_eq!(place(&mut s), 10.0 + 51.0 * 20.0 - 8.0);
    // It stays where it is as long as the element can be seen.
    let at = place(&mut s);
    s.t.app.show_in_page(v, "r55", false);
    assert_eq!(place(&mut s), at);
    s.t.app.show_in_page(v, "r10", false);
    assert!(place(&mut s) < 11.0 * 20.0 && s.sees("row10"));
    s.t.app.show_in_page(v, "r9999", false);
    s.t.app.set_page(v, "<b>short</b>");
    assert_eq!(place(&mut s), 0.0);
    // The end of the last line is not a line of its own.
    let height = |s: &mut Screen, html: &str| {
        s.t.app.set_page(v, html);
        s.draw();
        s.t.app.view(v).page.as_ref().unwrap().size.1
    };
    let code = "<style>code { background-color: transparent }</style><pre><code>a\nb";
    assert_eq!(
        height(&mut s, &format!("{code}\n</code></pre>")),
        height(&mut s, &format!("{code}</code></pre>"))
    );
    // Plugins may want all links.
    let page = s.t.app.view_mut(v).page.as_mut().unwrap();
    page.on_navigate = Some(std::rc::Rc::new(|app, href| app.log(format!("to {href}"))));
    page.on_close = Some(std::rc::Rc::new(|app| app.log("closed".to_owned())));
    s.t.app.set_page(v, "<a href='subl:new_file'>go</a>");
    s.click_on("go");
    s.t.app.close_view(v);
    assert_eq!(s.t.app.console, ["to subl:new_file", "closed"]);
}

/// Sizes are a part of those around, not of what the tag has without a style.
#[test]
fn page_sizes() {
    let html = "<style>h1 { font-size: 1.5em; margin: 0 } .a { font-size: 2em } .b { font-size: 3em }</style>
        <body style='margin: 0'><h1>one</h1><div class='a b'>two</div>three";
    let (mut s, _) = page("ui-sizes", html);
    let y: Vec<f32> = ["one", "two", "three"].iter().map(|t| s.find(t).1).collect();
    // Lines are 20 points high at the size of the text.
    let line = |size: f32| 20.0 * size;
    assert!((y[1] - y[0] - (line(1.5) + line(3.0)) / 2.0).abs() <= 1.0, "{y:?}");
    assert!((y[2] - y[1] - (line(3.0) + line(1.0)) / 2.0).abs() <= 1.0, "{y:?}");
}

#[test]
fn wrapped_backgrounds() {
    let words = "word ".repeat(30);
    let html =
        format!("<body style='margin: 0'>go <b style='background-color: #f00; padding: 2px'>{words}</b>x");
    let (s, _) = page("ui-wrapped", &html);
    let b = boxes(&s, RED);
    // One part in each line.
    assert_eq!(b.len(), 2, "{b:?}");
    assert_eq!((b[0][0], b[1][0]), (30.0, 0.0));
    assert!(b[0][2] > 900.0 && b[1][1] > b[0][1]);
}

#[test]
fn panels_with_input() {
    use remex_editor::app::Effect;
    let mut s = Screen::new("ui-io");
    let v = s.t.open("", "text|");
    let w = s.t.w;
    let (out, input) = (s.t.app.widget(w, "output.talk"), s.t.app.widget(w, "input.talk"));
    let submit: remex_editor::window::Submit =
        std::rc::Rc::new(|app, text| app.effects.push(Effect::OpenUrl(text)));
    s.t.app.window_mut(w).unwrap().inputs.insert("input.talk".into(), submit);
    s.t.run("show_panel", r#"{"panel": "output.talk"}"#);
    s.t.type_("hello");
    assert!(s.sees("hello"));
    assert_eq!(s.t.app.focused_view(), Some(input));
    assert!(v != out && s.t.app.text(v) == "text");
    s.t.keys("enter");
    s.t.settle();
    assert_eq!(s.t.app.text(input), "");
    assert!(s.t.app.effects.iter().any(|e| matches!(e, Effect::OpenUrl(u) if u == "hello")));
    assert!(!s.sees("hello"));
}

#[test]
fn closed_tabs_are_forgotten() {
    let mut s = Screen::new("ui-forget");
    s.t.open("", "first");
    s.draw();
    let few = s.ui.remembered();
    for _ in 0..5 {
        let v = s.t.open("Rust", "fn f() {}\n");
        s.draw();
        assert!(s.ui.remembered() > few);
        s.t.app.close_view(v);
        s.draw();
        assert_eq!(s.ui.remembered(), few);
    }
}

#[test]
fn hidden_lines_and_columns() {
    use remex_editor::layout::Columns;
    let mut s = Screen::new("ui-table");
    let v = s.t.open("CSV", "|id,name\n1,zzx\n2,y\n3,zzw\n");
    s.t.app.buffer_mut(v).name = "tab".into();
    s.t.app.view_mut(v).settings.set("spell_check", Value::Bool(true));
    let table = Columns { separator: b',', widths: vec![4.0; 2], ..Columns::default() };
    s.t.app.view_mut(v).set_columns(Some(table));
    let rope = s.t.app.rope(v);
    s.t.app.view_mut(v).hide_lines(&rope, vec![8..14, 14..18]);
    // The name is below the name, and what is hidden takes no space.
    let (name, w) = (s.find("name"), s.find("zzw"));
    assert_eq!((w.0, w.1), (name.0, name.1 + 20.0));
    assert!(!s.sees("zzx") && !s.sees("y"));
    // A click below the text and one on a cell.
    s.click(w, 1, 0);
    assert_eq!(s.t.app.view(v).selection.first().b, 20);
}

fn own_buttons(name: &str) -> Screen {
    let mut s = Screen::new(name);
    let controls = Controls {
        left: vec![Control::Menu],
        right: vec![Control::Minimize, Control::Maximize, Control::Close],
        maximized: false,
    };
    s.ui.set_controls(34.0, controls);
    s
}

fn press_key(s: &mut Screen, name: &str) {
    let text = if name.chars().count() == 1 { name } else { "" };
    let press = KeyPress { key: Key::new(0, name), text: text.to_owned(), digit: None };
    assert!(s.ui.key(&mut s.t.app, &press), "nothing wants {name}");
    s.t.settle();
    s.draw();
}

fn main_menu(s: &mut Screen, letter: Option<char>) {
    s.draw();
    assert!(s.ui.open_main_menu(&mut s.t.app, letter));
    s.draw();
}

#[test]
fn menus_with_the_mouse() {
    let mut s = own_buttons("ui-menu-mouse");
    let v = s.t.open("", "«abc»");
    s.click((20.0, 17.0), 1, 0);
    // The letters are wide here, so the menus lie on top of each other.
    let edit = s.find("Edit");
    s.click(edit, 1, 0);
    assert!(s.ui.has_menu() && s.sees("Undo"));
    s.click_on("Convert Case");
    s.click_on("Upper Case");
    assert!(!s.ui.has_menu());
    assert_eq!(s.t.app.text(v), "ABC");
    // A click elsewhere closes the menu, and does nothing else.
    s.click((20.0, 17.0), 1, 0);
    assert!(s.sees("Selection"));
    let before = s.t.app.view(v).selection.clone();
    s.click((980.0, 600.0), 1, 0);
    assert!(!s.ui.has_menu() && s.t.app.view(v).selection == before);
    // Menus follow the mouse after a moment.
    s.click((20.0, 17.0), 1, 0);
    let file = s.find("File");
    s.drag(file);
    assert!(!s.sees("New File"));
    std::thread::sleep(Duration::from_millis(160));
    s.draw();
    assert!(s.sees("New File"));
}

/// Keys and clicks may come faster than the screen is drawn.
#[test]
fn menus_that_are_gone_are_not_clicked() {
    let mut s = own_buttons("ui-menu-gone");
    s.t.open("", "«abc»");
    let escape = KeyPress { key: Key::new(0, "escape"), text: String::new(), digit: None };
    for keys in 1..4 {
        s.click((20.0, 17.0), 1, 0);
        s.click_on("Edit");
        let last = s.find("Convert Case");
        s.press(last, 1, 0);
        for _ in 0..keys {
            s.ui.key(&mut s.t.app, &escape);
        }
        s.ui.mouse_up(&mut s.t.app, last, false);
        s.ui.close_menu(&mut s.t.app);
    }
    assert_eq!(s.t.app.text(s.t.app.focused_view().unwrap()), "abc");
}

#[test]
fn context_menus_choose_on_release() {
    let mut s = own_buttons("ui-menu-release");
    let v = s.t.open("", "«abc» def");
    s.draw();
    let (x, y, _) = s.lines().into_iter().find(|l| l.1 > 34.0 && l.2.starts_with("abc")).unwrap();
    let at = (x + 5.0, y - 3.0);
    s.ui.mouse_down(&mut s.t.app, at, Button::Right, 1, 0);
    let name = s.t.app.effects.iter().find_map(|e| match e {
        Effect::ContextMenu(_, name) => Some(name.clone()),
        _ => None,
    });
    // The button may be up again before the menu opens.
    s.ui.mouse_up(&mut s.t.app, at, false);
    s.ui.open_context_menu(&mut s.t.app, &name.unwrap());
    assert!(s.ui.by_mouse);
    s.draw();
    assert!(s.ui.has_menu(), "a click leaves the menu open");
    let cut = s.find("Cut");
    s.ui.mouse_move(&mut s.t.app, cut);
    std::thread::sleep(Duration::from_millis(400));
    s.release(cut);
    assert!(!s.ui.has_menu());
    assert_eq!(s.t.app.text(v), " def");
}

#[test]
fn menus_with_the_keyboard() {
    let mut s = own_buttons("ui-menu-keys");
    let v = s.t.open("", "«abc»");
    assert!(!s.ui.open_main_menu(&mut s.t.app, Some('x')));
    main_menu(&mut s, Some('e'));
    assert!(s.sees("Undo"));
    press_key(&mut s, "escape");
    assert!(s.ui.has_menu() && !s.sees("Undo"));
    press_key(&mut s, "right");
    press_key(&mut s, "end");
    press_key(&mut s, "up");
    press_key(&mut s, "home");
    // Letters go through the items, and choose the only one in a submenu.
    let found = (1..12).any(|n| {
        main_menu(&mut s, Some('e'));
        (0..n).for_each(|_| press_key(&mut s, "c"));
        press_key(&mut s, "right");
        s.sees("Upper Case")
    });
    assert!(found);
    press_key(&mut s, "u");
    assert!(!s.ui.has_menu());
    assert_eq!(s.t.app.text(v), "ABC");
    main_menu(&mut s, None);
    for _ in 0..3 {
        press_key(&mut s, "escape");
        if !s.ui.has_menu() {
            break;
        }
    }
    assert!(!s.ui.takes_keys());
}

/// Long menus stay inside of the window and scroll.
#[test]
fn menus_in_small_windows() {
    let mut s = own_buttons("ui-menu-small");
    s.ui.size = (420.0, 200.0);
    s.t.open("", "abc|");
    let all = menu::load(&mut s.t.app, "Main");
    let last = all.iter().rfind(|m| !m.children.is_empty()).unwrap();
    let below = last.children.iter().find(|m| !m.separator).unwrap().caption.clone();
    main_menu(&mut s, None);
    assert!(!s.sees(&below));
    press_key(&mut s, "end");
    assert!(s.sees(&last.caption));
    press_key(&mut s, "enter");
    assert!(s.sees(&below));
    let inside = |i: &remex_ui::Instance| i.clip[0] >= 0.0 && i.clip[3] <= 200.0;
    assert!(s.ui.scene.instances.iter().all(inside));
    // Macs have this in a menu of the system.
    if cfg!(not(target_os = "macos")) {
        assert!(last.caption == "Help" && s.sees("About Remex"));
        press_key(&mut s, "a");
        let asks = |e: &Effect| matches!(e, Effect::Ask(t, ..) if t.starts_with("Remex "));
        assert!(s.t.app.effects.iter().any(asks));
    }
}

#[test]
fn questions() {
    let mut s = own_buttons("ui-questions");
    let v = s.t.open("", "abc|");
    let answers = Rc::new(RefCell::new(vec![]));
    let ask = |s: &mut Screen| {
        let buttons = ["Save", "Don't Save", "Cancel"].map(str::to_owned).to_vec();
        let to = answers.clone();
        let done = move |_: &mut App, i: usize| to.borrow_mut().push(i);
        let text = "Save changes to “a file with a long name” before closing? They are lost otherwise.";
        s.ui.ask(&mut s.t.app, text, buttons, false, Box::new(done));
    };
    ask(&mut s);
    assert!(s.sees("They are lost") && s.ui.takes_keys());
    // Nothing below gets the mouse.
    let text = s.find("abc");
    s.click(text, 2, 0);
    assert!(answers.borrow().is_empty() && s.t.app.view(v).selection.first().is_empty());
    s.click_on("Don't Save");
    ask(&mut s);
    press_key(&mut s, "escape");
    ask(&mut s);
    press_key(&mut s, "enter");
    ask(&mut s);
    press_key(&mut s, "d");
    ask(&mut s);
    press_key(&mut s, "left");
    press_key(&mut s, "enter");
    assert_eq!(*answers.borrow(), [1, 2, 0, 1, 1]);
    // Two at once are asked one after the other.
    ask(&mut s);
    ask(&mut s);
    press_key(&mut s, "enter");
    assert!(s.ui.takes_keys());
    s.ui.cancel_questions(&mut s.t.app);
    assert_eq!(answers.borrow()[5..], [0, 2]);
}

/// Somebody who types does not see the question that comes between.
#[test]
fn typing_does_not_answer() {
    let mut s = own_buttons("ui-sudden");
    s.t.open("", "abc|");
    let answers = Rc::new(RefCell::new(vec![]));
    let to = answers.clone();
    let done = move |_: &mut App, i: usize| to.borrow_mut().push(i);
    let buttons = ["Reload", "Keep My Changes"].map(str::to_owned).to_vec();
    s.ui.ask(&mut s.t.app, "Load it again?", buttons, true, Box::new(done));
    for key in ["r", "enter", "space", "k"] {
        press_key(&mut s, key);
    }
    assert!(s.ui.has_question() && answers.borrow().is_empty());
    std::thread::sleep(Duration::from_millis(650));
    press_key(&mut s, "enter");
    assert_eq!(*answers.borrow(), [1]);
}

#[test]
fn titles_of_dialogs() {
    use remex_ui::float::split_title;
    assert_eq!(split_title("Quit?"), ("Quit?", ""));
    assert_eq!(split_title("It is there. Remove it."), ("It is there.", "Remove it."));
    assert_eq!(
        split_title("Install “x” 1.0?\n\nFrom y. Not z.\n\nA. B"),
        ("Install “x” 1.0?", "From y. Not z.\n\nA. B")
    );
}

#[test]
fn buttons_of_the_window() {
    let mut s = own_buttons("ui-controls");
    s.t.app.window_mut(s.t.w).unwrap().side_bar_visible = false;
    for i in 0..12 {
        let file = s.t.file(&format!("tab-number-{i}.txt"), "text");
        s.t.app.open_file(s.t.w, &file, Default::default());
    }
    s.t.settle();
    s.draw();
    // Tabs leave the buttons and some room to move the window alone.
    let place = s.ui.tab_place(s.t.app.window(s.t.w).unwrap().active_view().unwrap()).unwrap();
    assert!(place.right() <= 1000.0 - 3.0 * 34.0 - 32.0, "{place:?}");
    assert!(s.ui.is_title_bar((1000.0 - 3.0 * 34.0 - 16.0, 10.0)) && !s.ui.is_title_bar((985.0, 10.0)));
    let count = |s: &Screen, f: fn(&Effect) -> bool| s.t.app.effects.iter().filter(|e| f(e)).count();
    s.click((900.0, 10.0), 1, 0);
    s.click((950.0, 10.0), 1, 0);
    assert_eq!(count(&s, |e| matches!(e, Effect::Minimize(_))), 1);
    assert_eq!(count(&s, |e| matches!(e, Effect::Maximize(_))), 1);
    // Whoever moves away before letting go changed their mind.
    s.press((985.0, 10.0), 1, 0);
    s.release((900.0, 100.0));
    assert_eq!(s.t.app.windows.len(), 1);
    s.click((985.0, 10.0), 1, 0);
    assert!(s.t.app.windows.is_empty());
}
