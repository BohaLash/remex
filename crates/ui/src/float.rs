//! Menus and questions on top of a window, for platforms that have no own ones.

use crate::menu::{self, MenuItem};
use crate::paint::{self, Painter};
use crate::scene::{FontId, Rect};
use crate::ui::{Target, Ui};
use remex_config::Value;
use remex_editor::context::KeyPress;
use remex_editor::keymap::mods;
use remex_editor::{App, ChoiceDone};
use remex_theme::{Attrs, Color};
use std::time::{Duration, Instant};

/// Can there be any? Otherwise what draws them is left out of the program, which
/// makes that for the Mac smaller.
const EXIST: bool = cfg!(feature = "float");

const ROW: f32 = 24.0;
const LINE: f32 = 9.0;
const PAD: f32 = 5.0;

/// How long the mouse has to stay on an item until its menu opens, so that one
/// can move across others to a menu that is open.
const DELAY: Duration = Duration::from_millis(140);

/// Letting go of the button this long after the press that opened a menu
/// chooses an item. Sooner it was only a click.
const CLICK: Duration = Duration::from_millis(350);

/// Where a menu opens.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    At((f32, f32)),
    Below(Rect),
    Beside(Rect),
}

struct Level {
    items: Vec<MenuItem>,
    anchor: Anchor,
    /// The item of the level before that this is the menu of.
    from: usize,
    selected: Option<usize>,
    scroll: f32,
    /// The selected item has to come into view.
    reveal: bool,
}

pub(crate) struct Menu {
    levels: Vec<Level>,
    opened: Instant,
    /// A button went down in the menu.
    pressed: bool,
    /// The item that the mouse is on, and since when.
    hover: Option<(usize, usize, Instant)>,
}

/// A question with buttons, where the last one is for escape.
pub(crate) struct Question {
    title: String,
    text: String,
    buttons: Vec<String>,
    selected: usize,
    /// Until then keys are meant for the text that somebody is typing.
    calm: Option<Instant>,
    done: ChoiceDone,
}

/// How long nothing may be typed before keys answer a sudden question.
const CALM: Duration = Duration::from_millis(600);

impl Level {
    fn new(items: Vec<MenuItem>, anchor: Anchor, from: usize) -> Level {
        Level { items, anchor, from, selected: None, scroll: 0.0, reveal: false }
    }

    /// The next item that can be chosen, starting behind one.
    fn step(&self, by: isize) -> Option<usize> {
        let n = self.items.len() as isize;
        let first = if by > 0 { -1 } else { n };
        let from = self.selected.map_or(first, |s| s as isize);
        (1..=n).map(|k| (from + k * by).rem_euclid(n.max(1)) as usize).find(|i| can_choose(&self.items[*i]))
    }

    fn select(&mut self, i: Option<usize>) {
        if i.is_some() {
            (self.selected, self.reveal) = (i, true);
        }
    }
}

fn is_inert(m: &MenuItem) -> bool {
    m.disabled || m.children.is_empty() && m.command.is_empty()
}

fn can_choose(m: &MenuItem) -> bool {
    !m.separator && !is_inert(m)
}

/// The first sentence or paragraph is the title of a dialog, whichever is
/// shorter.
pub fn split_title(text: &str) -> (&str, &str) {
    let first = text.split("\n\n").next().unwrap_or(text);
    let end = first.find(". ").map_or(first.len(), |i| i + 1);
    (&text[..end], text[end..].trim_start())
}

/// Breaks a text into lines of a width.
pub(crate) fn wrap(p: &Painter, font: FontId, text: &str, width: f32) -> Vec<String> {
    let mut out = vec![];
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            if !line.is_empty() && p.text_width(font, &line) + p.text_width(font, word.trim_end()) > width {
                out.push(std::mem::take(&mut line));
            }
            // A path may be longer than a line.
            for c in paint::clusters(word) {
                if p.text_width(font, &line) + p.text_width(font, c) > width && c != " " {
                    out.push(std::mem::take(&mut line));
                }
                line.push_str(c);
            }
        }
        out.push(line);
    }
    out
}

impl Menu {
    /// What is on the screen may be older than the menu.
    fn has(&self, level: usize, item: usize) -> bool {
        self.levels.get(level).is_some_and(|l| item < l.items.len())
    }
}

impl Ui {
    /// Shows a menu. Nothing happens if it has no items.
    pub fn open_menu(&mut self, app: &mut App, items: Vec<MenuItem>, at: Anchor) {
        self.close_menu(app);
        if !items.is_empty() {
            let levels = vec![Level::new(items, at, 0)];
            self.menu = Some(Menu { levels, opened: Instant::now(), pressed: false, hover: None });
            app.redraw = true;
        }
    }

    /// Opens a context menu at the mouse, or at the caret for the keyboard.
    pub fn open_context_menu(&mut self, app: &mut App, name: &str) {
        let items = menu::load(app, name);
        let mouse = self.mouse.filter(|_| self.by_mouse);
        let caret = || self.caret_rect(app).map_or(Anchor::At((20.0, 40.0)), Anchor::Below);
        let at = mouse.map_or_else(caret, Anchor::At);
        self.open_menu(app, items, at);
    }

    /// Opens the menu with everything, and maybe one of the menus in it.
    pub fn open_main_menu(&mut self, app: &mut App, letter: Option<char>) -> bool {
        let items = menu::load(app, "Main");
        let first = |m: &MenuItem| m.caption.chars().next().map(|c| c.to_ascii_lowercase());
        let at = match letter {
            // Others have the first letters of these.
            Some('i' | 'I') => items.iter().position(|m| m.id == "find"),
            Some('n' | 'N') => items.iter().position(|m| m.id == "preferences"),
            Some(c) => items.iter().position(|m| first(m) == Some(c.to_ascii_lowercase())),
            None => None,
        };
        if letter.is_some() && at.is_none() {
            return false;
        }
        let button = self.menu_button().unwrap_or(Rect::new(4.0, 0.0, 28.0, self.title_bar.0.max(4.0)));
        self.open_menu(app, items, Anchor::Below(button));
        if let Some(m) = &mut self.menu {
            m.levels[0].select(at);
            if at.is_some() {
                self.enter_submenu(true);
            }
        }
        true
    }

    pub fn has_menu(&self) -> bool {
        self.menu.is_some()
    }

    /// Whether the menu below the button for it is open.
    pub(crate) fn has_main_menu(&self) -> bool {
        let anchor = self.menu.as_ref().map(|m| m.levels[0].anchor);
        matches!(anchor, Some(Anchor::Below(r)) if self.menu_button().is_some_and(|b| b == r))
    }

    pub fn close_menu(&mut self, app: &mut App) {
        if self.menu.take().is_some() {
            app.redraw = true;
        }
    }

    /// Asks something in a dialog. The keys belong to it until it is answered. If
    /// it is `sudden`, nobody waits for it: then typing on does not answer it, and
    /// the return key does nothing that cannot be undone.
    pub fn ask(&mut self, app: &mut App, text: &str, buttons: Vec<String>, sudden: bool, done: ChoiceDone) {
        self.close_menu(app);
        let (title, rest) = split_title(text);
        let (title, text) = (title.to_owned(), rest.to_owned());
        let selected = if sudden { buttons.len().saturating_sub(1) } else { 0 };
        let calm = sudden.then(|| Instant::now() + CALM);
        self.questions.push(Question { title, text, buttons, selected, calm, done });
        app.redraw = true;
    }

    /// Does a menu or a question get the keys?
    pub fn takes_keys(&self) -> bool {
        self.menu.is_some() || !self.questions.is_empty()
    }

    pub fn has_question(&self) -> bool {
        !self.questions.is_empty()
    }

    fn answer(&mut self, app: &mut App, choice: usize) {
        if self.questions.first().is_some_and(|q| choice < q.buttons.len()) {
            let q = self.questions.remove(0);
            app.redraw = true;
            (q.done)(app, choice);
        }
    }

    /// Answers all questions with the button for escape.
    pub fn cancel_questions(&mut self, app: &mut App) {
        for q in std::mem::take(&mut self.questions) {
            (q.done)(app, q.buttons.len().saturating_sub(1));
        }
    }

    /// Opens the menu of the selected item in the last level.
    fn enter_submenu(&mut self, select: bool) -> bool {
        let Some(m) = &mut self.menu else { return false };
        let level = m.levels.last().expect("there is always one");
        let Some(i) = level.selected else { return false };
        if level.items[i].children.is_empty() || level.items[i].disabled {
            return false;
        }
        // Its place is known once the item was drawn.
        let mut next = Level::new(level.items[i].children.clone(), Anchor::Beside(Rect::default()), i);
        if select {
            next.select(next.step(1));
        }
        m.levels.push(next);
        m.hover = None;
        true
    }

    fn choose(&mut self, app: &mut App) {
        let Some(m) = &self.menu else { return };
        let level = m.levels.last().expect("there is always one");
        let Some(item) = level.selected.map(|i| level.items[i].clone()).filter(can_choose) else { return };
        if self.enter_submenu(true) {
            return;
        }
        self.close_menu(app);
        menu::activate(app, Some(self.window), &item);
    }

    /// Gives a key to a menu or question. Returns whether there is one.
    pub fn key(&mut self, app: &mut App, press: &KeyPress) -> bool {
        if !self.takes_keys() {
            return false;
        }
        app.redraw = true;
        let name = &press.key.name[..];
        let letter = press.text.chars().next().or(name.chars().next().filter(|_| name.chars().count() == 1));
        let letter = letter.filter(|c| c.is_alphanumeric()).and_then(|c| c.to_lowercase().next());
        let starts = |text: &str| {
            letter.is_some() && text.chars().next().and_then(|c| c.to_lowercase().next()) == letter
        };
        let Some(m) = &mut self.menu else {
            let q = &mut self.questions[0];
            let n = q.buttons.len();
            let answers = letter.is_some() || matches!(name, "enter" | "keypad_enter" | "space" | " ");
            if answers && q.calm.is_some_and(|t| Instant::now() < t) {
                q.calm = Some(Instant::now() + CALM);
                return true;
            }
            match name {
                "escape" => self.answer(app, n - 1),
                "enter" | "keypad_enter" | "space" | " " => {
                    let choice = q.selected;
                    self.answer(app, choice);
                }
                // The first button is at the right.
                "left" | "down" => q.selected = (q.selected + 1).min(n - 1),
                "right" | "up" => q.selected = q.selected.saturating_sub(1),
                "tab" if press.key.mods & mods::SHIFT != 0 => q.selected = (q.selected + 1) % n,
                "tab" => q.selected = (q.selected + n - 1) % n,
                _ if press.key.mods & (mods::CTRL | mods::SUPER) != 0 => {}
                _ => {
                    if let Some(i) = q.buttons.iter().position(|b| starts(b)) {
                        self.answer(app, i);
                    }
                }
            }
            return true;
        };
        // The mouse only counts again once it moves.
        m.hover = None;
        let depth = m.levels.len();
        let level = m.levels.last_mut().expect("there is always one");
        match name {
            "escape" | "left" if depth > 1 => drop(m.levels.pop()),
            "escape" | "f10" | "alt" => self.close_menu(app),
            "up" => level.select(level.step(-1)),
            "down" | "tab" => level.select(level.step(1)),
            "home" | "pageup" => {
                level.selected = None;
                level.select(level.step(1));
            }
            "end" | "pagedown" => {
                level.selected = None;
                level.select(level.step(-1));
            }
            "right" => drop(self.enter_submenu(true)),
            "enter" | "keypad_enter" | "space" | " " => self.choose(app),
            _ => {
                // Letters go through the items that start with them.
                let fits: Vec<usize> = (0..level.items.len())
                    .filter(|i| can_choose(&level.items[*i]) && starts(&level.items[*i].caption))
                    .collect();
                let next = fits.iter().find(|i| level.selected.is_none_or(|s| **i > s)).or(fits.first());
                level.select(next.copied());
                if fits.len() == 1 && depth > 1 {
                    self.choose(app);
                }
            }
        }
        true
    }

    /// The mouse moved over a menu.
    pub(crate) fn menu_mouse(&mut self, at: (f32, f32)) {
        if !EXIST {
            return;
        }
        let target = self.target(at).map(|t| t.1);
        let Some(m) = &mut self.menu else { return };
        match target {
            Some(Target::MenuRow(l, i)) if m.has(l, i) => {
                if m.hover.is_none_or(|h| (h.0, h.1) != (l, i)) {
                    m.hover = Some((l, i, Instant::now()));
                }
                let level = &mut m.levels[l];
                if level.items[i].separator || is_inert(&level.items[i]) {
                    level.selected = None;
                } else {
                    level.selected = Some(i);
                }
                // What the menu belongs to stays marked.
                for l in 1..=l {
                    m.levels[l - 1].selected = Some(m.levels[l].from);
                }
            }
            _ => m.hover = None,
        }
    }

    /// Opens and closes menus where the mouse has been for a while.
    fn follow_mouse(&mut self) {
        let Some(m) = &mut self.menu else { return };
        let Some((l, i, since)) = m.hover else { return };
        if m.levels.get(l + 1).is_some_and(|next| next.from == i) {
            return;
        }
        let has_more = m.levels.len() > l + 1;
        let opens = m.levels.get(l).is_some_and(|l| !l.items[i].children.is_empty() && !l.items[i].disabled);
        if !has_more && !opens {
            return;
        }
        match DELAY.checked_sub(since.elapsed()).filter(|d| !d.is_zero()) {
            Some(rest) => self.wake_in(rest),
            None => {
                m.levels.truncate(l + 1);
                let hover = m.hover;
                self.enter_submenu(false);
                if let Some(m) = &mut self.menu {
                    m.hover = hover;
                }
            }
        }
    }

    /// A button went down while there is a menu or a question. Returns whether
    /// that was all.
    pub(crate) fn press_float(&mut self, app: &mut App, target: &Option<Target>) -> bool {
        if !EXIST {
            return false;
        }
        match (target, &mut self.menu) {
            (Some(Target::MenuRow(l, i)), Some(m)) => {
                m.pressed = true;
                if m.has(*l, *i) && m.levels.get(l + 1).is_none_or(|n| n.from != *i) {
                    m.levels.truncate(l + 1);
                    m.levels[*l].selected = Some(*i).filter(|i| can_choose(&m.levels[*l].items[*i]));
                    self.enter_submenu(false);
                }
                true
            }
            (Some(Target::Nothing), Some(_)) => true,
            (_, Some(_)) => {
                self.close_menu(app);
                true
            }
            (Some(Target::Answer(i)), None) => {
                if let Some(q) = self.questions.first_mut().filter(|q| *i < q.buttons.len()) {
                    q.selected = *i;
                }
                true
            }
            _ => !self.questions.is_empty(),
        }
    }

    pub(crate) fn release_float(&mut self, app: &mut App, target: Option<Target>, pressed: Option<Target>) {
        if !EXIST {
            return;
        }
        match (target, &mut self.menu) {
            (Some(Target::MenuRow(l, i)), Some(m))
                if m.has(l, i) && (m.pressed || m.opened.elapsed() > CLICK) =>
            {
                m.pressed = true;
                let item = &m.levels[l].items[i];
                if l + 1 == m.levels.len() && item.children.is_empty() && can_choose(item) {
                    m.levels[l].selected = Some(i);
                    self.choose(app);
                }
            }
            (Some(Target::Answer(i)), None) if pressed == Some(Target::Answer(i)) => self.answer(app, i),
            _ => {}
        }
    }

    pub(crate) fn scroll_menu(&mut self, at: (f32, f32), dy: f32) {
        if !EXIST {
            return;
        }
        if let (Some((_, Target::MenuRow(l, _))), Some(m)) = (self.target(at), &mut self.menu)
            && let Some(level) = m.levels.get_mut(l)
        {
            m.hover = None;
            level.scroll -= dy;
        }
    }
}

pub(crate) fn draw(ui: &mut Ui, p: &mut Painter) {
    if !EXIST {
        return;
    }
    if !ui.questions.is_empty() {
        question(ui, p);
    }
    ui.follow_mouse();
    let Some(mut m) = ui.menu.take() else { return };
    ui.hit(Rect::new(0.0, 0.0, ui.size.0, ui.size.1), Target::Outside);
    let mut beside = None;
    for (n, level) in m.levels.iter_mut().enumerate() {
        if let (Anchor::Beside(r), Some(b)) = (&mut level.anchor, beside) {
            *r = b;
        }
        beside = menu_level(ui, p, level, n);
    }
    ui.menu = Some(m);
}

/// The background of something that floats.
fn raised(p: &mut Painter, r: Rect, f: impl FnOnce(&mut Painter)) {
    p.on_top(|p| {
        p.shadow(Rect::new(r.x, r.y + 3.0, r.w, r.h), Color::BLACK.with_alpha(0.30), 12.0);
        p.node("overlay_control", Attrs::default(), 0, r, |p, props| {
            if let Some(c) = props.color("border_color") {
                p.outline(r, c, props.num("corner_radius").unwrap_or(0.0), 1.0);
            }
            f(p);
        });
    });
}

/// Draws one menu. Returns where the selected item is.
fn menu_level(ui: &mut Ui, p: &mut Painter, level: &mut Level, n: usize) -> Option<Rect> {
    let label = p.props("quick_panel_label", Attrs::default());
    let small = p.props("quick_panel_path_label", Attrs::default());
    let (font, key_font) = (p.font(&label, 12.5), p.font(&small, 11.0));
    let height = |m: &MenuItem| if m.separator { LINE } else { ROW };
    let keys: Vec<String> = level.items.iter().map(|m| m.keys.clone()).collect();
    let widest = |w: &mut dyn Iterator<Item = f32>| w.fold(0.0, f32::max);
    let names = widest(&mut level.items.iter().map(|m| p.text_width(font, &m.caption)));
    let hints = widest(&mut keys.iter().map(|k| p.text_width(key_font, k)));
    let checks = if level.items.iter().any(|m| m.checked) { 20.0 } else { 8.0 };
    let more = if level.items.iter().any(|m| !m.children.is_empty()) { 14.0 } else { 0.0 };
    let gap = if hints > 0.0 { 28.0 } else { 12.0 };
    let w = (checks + names + gap + hints.max(more) + 10.0 + PAD * 2.0).ceil();
    let w = w.max(140.0).min(ui.size.0 - 8.0);
    let all = level.items.iter().map(height).sum::<f32>() + PAD * 2.0;
    let h = all.min(ui.size.1 - 8.0);
    let (x, y) = match level.anchor {
        Anchor::At((x, y)) => {
            let left = if x + w > ui.size.0 - 4.0 && x > w { x - w } else { x + 1.0 };
            (left, if y + h > ui.size.1 - 4.0 && y > h { y - h } else { y + 1.0 })
        }
        Anchor::Below(r) => {
            let below = r.bottom() + 1.0;
            (r.x, if below + h > ui.size.1 - 4.0 && r.y > h { r.y - h - 1.0 } else { below })
        }
        Anchor::Beside(r) => {
            let right = r.right() + PAD - 1.0;
            (if right + w > ui.size.0 - 4.0 { r.x - PAD - w + 1.0 } else { right }, r.y - PAD)
        }
    };
    let x = x.min(ui.size.0 - w - 4.0).max(4.0).round();
    let y = y.min(ui.size.1 - h - 4.0).max(4.0).round();
    let r = Rect::new(x, y, w, h);
    let room = all - h;
    if level.reveal
        && let Some(s) = level.selected
    {
        let top: f32 = level.items[..s].iter().map(height).sum();
        level.scroll = level.scroll.max(top + ROW + PAD * 2.0 - h).min(top);
        level.reveal = false;
    }
    level.scroll = level.scroll.clamp(0.0, room.max(0.0));
    ui.hit(r, Target::Nothing);
    let mut chosen = None;
    raised(p, r, |p| {
        let inner = r.inset([PAD; 4]);
        p.clipped(r.inset([1.0; 4]), |p| {
            let mut y = inner.y - level.scroll;
            for (i, m) in level.items.iter().enumerate() {
                let place = Rect::new(inner.x, y, inner.w, height(m));
                y += place.h;
                if place.bottom() < r.y || place.y > r.bottom() {
                    continue;
                }
                ui.hit(place.intersect(&p.clip()), Target::MenuRow(n, i));
                if m.separator {
                    let color = p.text_color(&label).fade(0.16);
                    p.rect(Rect::new(place.x + 4.0, place.y + 4.0, place.w - 8.0, 1.0), color);
                    continue;
                }
                let on = level.selected == Some(i);
                if on {
                    chosen = Some(place);
                }
                let attrs = Attrs::default().with(Attrs::SELECTED, on);
                p.node("quick_panel_row", attrs, (n * 1000 + i) as u64, place, |p, _| {
                    let own = p.props("quick_panel_label", attrs);
                    let front = if on { own.color("selected_fg") } else { None };
                    let color = front.unwrap_or(p.text_color(&own));
                    let color = if is_inert(m) { color.fade(0.4) } else { color };
                    let mut c = place;
                    let check = c.cut_left(checks);
                    if m.checked {
                        paint::check(p, check, color);
                    }
                    let end = c.cut_right(10.0);
                    if !m.children.is_empty() {
                        let arrow = Rect::new(end.x - 6.0, end.y, 10.0, end.h);
                        paint::chevron_right(p, arrow, color.fade(0.7));
                    }
                    if !keys[i].is_empty() {
                        let own = p.props("quick_panel_path_label", attrs);
                        let color = if on { color.fade(0.8) } else { p.text_color(&own) };
                        let wide = p.text_width(key_font, &keys[i]);
                        let place = c.cut_right(wide + 0.5);
                        p.label(key_font, &keys[i], place, color);
                    }
                    p.label(font, &m.caption, c, color);
                });
            }
            // Arrows show that there is more.
            let color = p.text_color(&label).fade(0.6);
            if level.scroll > 0.0 {
                paint::chevron_up(p, Rect::new(r.right() - 16.0, r.y + 1.0, 10.0, 10.0), color);
            }
            if level.scroll < room {
                paint::chevron_down(p, Rect::new(r.right() - 16.0, r.bottom() - 11.0, 10.0, 10.0), color);
            }
        });
    });
    chosen
}

fn question(ui: &mut Ui, p: &mut Painter) {
    let all = Rect::new(0.0, 0.0, ui.size.0, ui.size.1);
    let q = &ui.questions[0];
    let bold =
        p.backend.font(&crate::FontSpec { family: String::new(), size: 14.0, bold: true, italic: false });
    let plain =
        p.backend.font(&crate::FontSpec { family: String::new(), size: 12.5, bold: false, italic: false });
    const BUTTON: f32 = 28.0;
    let button_width = |p: &Painter, b: &str| (p.text_width(plain, b) + 28.0).ceil().max(76.0);
    let buttons: f32 = q.buttons.iter().map(|b| button_width(p, b) + 8.0).sum();
    let longest = |font, text: &str| text.lines().map(|l| p.text_width(font, l)).fold(0.0, f32::max);
    let most = (ui.size.0 - 64.0).max(120.0);
    let width = longest(bold, &q.title).max(longest(plain, &q.text)).min(400.0).max(buttons).max(260.0);
    let width = width.min(most).ceil();
    let line = |p: &Painter, font, by: f32| {
        let m = p.backend.metrics(font);
        ((m.ascent + m.descent) * by).ceil()
    };
    let (title_h, text_h) = (line(p, bold, 1.2), line(p, plain, 1.25));
    let title = wrap(p, bold, &q.title, width);
    let mut text = if q.text.is_empty() { vec![] } else { wrap(p, plain, &q.text, width) };
    // What does not fit is left out, but never the buttons.
    let room = ui.size.1 - 40.0 - 40.0 - BUTTON - 18.0 - title.len() as f32 * title_h - 8.0;
    let fits = (room / text_h).max(0.0) as usize;
    if text.len() > fits {
        text.truncate(fits);
        if let Some(l) = text.last_mut() {
            l.push('…');
        }
    }
    let gap = if text.is_empty() { 0.0 } else { 8.0 };
    let h = 20.0 + title.len() as f32 * title_h + gap + text.len() as f32 * text_h + 18.0 + BUTTON + 18.0;
    let r = all.center(width + 40.0, h);
    // Rather in the upper half, as the eyes are there.
    let r = Rect::new(r.x.round(), (r.y * 0.72).round(), r.w, r.h);
    let (names, selected) = (q.buttons.clone(), q.selected);
    ui.hit(all, Target::Nothing);
    let mut targets = vec![];
    p.on_top(|p| p.rect(all, Color::BLACK.with_alpha(0.28)));
    raised(p, r, |p| {
        let label = p.props("quick_panel_label", Attrs::default());
        let color = p.text_color(&label);
        let mut c = r.inset([20.0, 20.0, 20.0, 18.0]);
        for l in &title {
            let row = c.cut_top(title_h);
            p.label(bold, l, row.inset([0.0, 0.0, -20.0, 0.0]), color);
        }
        c.cut_top(gap);
        for l in &text {
            let row = c.cut_top(text_h);
            p.label(plain, l, row.inset([0.0, 0.0, -20.0, 0.0]), color.fade(0.8));
        }
        let mut row = c.cut_bottom(BUTTON);
        for (i, name) in names.iter().enumerate() {
            let place = row.cut_right(button_width(p, name));
            row.cut_right(8.0);
            let hover = p.hovered(place);
            let on = i == selected;
            let attrs = Attrs::default().with(Attrs::HOVER, hover);
            p.node("button_control", attrs, i as u64, place, |p, _| {
                let own = p.props("label_control", Attrs::default());
                let mut front = p.text_color(&own);
                if on {
                    // The one for the enter key looks like a selected row.
                    p.leaf("quick_panel_row", Attrs::SELECTED, i as u64, place);
                    front = label.color("selected_fg").unwrap_or(front);
                } else {
                    p.outline(place, front.fade(0.18), 5.0, 1.0);
                }
                let wide = p.text_width(plain, name);
                p.label(plain, name, place.center(wide, place.h), front);
            });
            targets.push((place, Target::Answer(i)));
        }
    });
    targets.into_iter().for_each(|(r, t)| ui.hit(r, t));
}

/// What the window and help menus have where the system adds nothing to them.
/// There is also no dialog that opens both files and folders.
pub(crate) fn own_menus(app: &App, items: &mut [MenuItem]) {
    let line = || MenuItem { separator: true, ..MenuItem::default() };
    let [file, window, help] = ["file", "window", "help"].map(|id| items.iter().position(|m| m.id == id));
    if let Some(file) = file.map(|i| &mut items[i].children)
        && let Some(open) = file.iter().position(|m| m.command == "prompt_open")
    {
        let one = |caption: &str, command| {
            let keys = app.prefs.keymap.keys_for(command, &Value::Null).unwrap_or_default();
            MenuItem { keys, ..MenuItem::new(caption, command, &[]) }
        };
        file.splice(
            open..=open,
            [one("Open File…", "prompt_open_file"), one("Open Folder…", "prompt_open_folder")],
        );
    }
    if let Some(i) = window {
        let mut all = vec![
            MenuItem::new("Minimize", "minimize_window", &[]),
            MenuItem::new("Maximize", "maximize_window", &[]),
            MenuItem::new("Full Screen", "toggle_full_screen", &[]),
        ];
        all.push(line());
        for w in &app.windows {
            let id = Value::Int(w.id.0 as i64);
            let mut item = MenuItem::new(app.window_title(w.id), "bring_window_to_front", &[("id", id)]);
            item.checked = app.active_window == Some(w.id);
            all.push(item);
        }
        for m in &mut all {
            m.keys = app.prefs.keymap.keys_for(&m.command, &m.args).unwrap_or_default();
        }
        items[i].children.splice(0..0, all);
    }
    if let Some(i) = help {
        let site = Value::from("https://github.com/bohalash/remex#readme");
        items[i].children.extend([
            MenuItem::new("Documentation", "open_url", &[("url", site)]),
            line(),
            MenuItem::new("About Remex", "about", &[]),
        ]);
    }
}
