//! The buttons of a window and its title, for windows that draw their own bar.

use crate::chrome;
use crate::paint::{self, Painter};
use crate::scene::{FontSpec, Rect};
use crate::ui::{Target, Ui};
use remex_config::Value;
use remex_editor::{App, Effect};
use remex_theme::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// Opens the menu that is a bar elsewhere.
    Menu,
    Minimize,
    Maximize,
    Close,
}

/// What a window has in its title bar, and at which side.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Controls {
    pub left: Vec<Control>,
    pub right: Vec<Control>,
    pub maximized: bool,
}

const WIDTH: f32 = 34.0;

impl Controls {
    /// How much of the bar the buttons need at both ends.
    pub fn room(&self) -> (f32, f32) {
        let side = |list: &[Control]| if list.is_empty() { 0.0 } else { list.len() as f32 * WIDTH + 4.0 };
        (side(&self.left), side(&self.right))
    }
}

impl Ui {
    /// Where the button of the menu is.
    pub(crate) fn menu_button(&self) -> Option<Rect> {
        self.hits.iter().find(|h| h.1 == Target::Control(Control::Menu)).map(|h| h.0)
    }

    /// Changes the buttons, and what they leave of the bar.
    pub fn set_controls(&mut self, height: f32, controls: Controls) {
        self.title_bar = (height, controls.room().0);
        self.controls = controls;
    }

    pub(crate) fn use_control(&mut self, app: &mut App, c: Control) {
        let w = self.window;
        match c {
            Control::Menu => drop(self.open_main_menu(app, None)),
            Control::Minimize => app.effects.push(Effect::Minimize(w)),
            Control::Maximize => app.effects.push(Effect::Maximize(w)),
            Control::Close => drop(app.run_in(Some(w), None, "close_window", &Value::Null)),
        }
    }
}

/// Draws the buttons, and the title where there are no tabs.
pub fn draw(ui: &mut Ui, p: &mut Painter, app: &App, title: bool) {
    let height = ui.title_bar.0;
    let controls = ui.controls.clone();
    if height <= 0.0 {
        return;
    }
    let back = ui.title_color();
    let front = if back.brightness() < 0.5 { Color::WHITE } else { Color::BLACK };
    let strength = if ui.key { 1.0 } else { 0.55 };
    let (left, right) = controls.room();
    if title {
        let view = app.window(ui.window).and_then(|w| w.active_view());
        let text = view.map_or("Remex".to_owned(), |v| app.buffer(v).title());
        let font = FontSpec { family: String::new(), size: 12.5, bold: true, italic: false };
        let font = p.backend.font(&font);
        let side = left.max(right) + chrome::FILE_ICON;
        let bar = Rect::new(side, 0.0, ui.size.0 - side * 2.0, height);
        let wide = p.text_width(font, &text).min(bar.w);
        if bar.w > 40.0 {
            p.label(font, &text, bar.center(wide, height), front.fade(0.7 * strength));
        }
    }
    let ends = [(4.0, &controls.left), (ui.size.0 - right, &controls.right)];
    for (x, list) in ends {
        for (i, c) in list.iter().enumerate() {
            let r = Rect::new(x + i as f32 * WIDTH, 0.0, WIDTH, height);
            let hover = p.hovered(r);
            let ground = r.center(26.0, 24.0_f32.min(height - 4.0));
            let open = *c == Control::Menu && ui.has_main_menu();
            if hover || open {
                let color = match c {
                    Control::Close => Color::new(0.86, 0.23, 0.2, 1.0),
                    _ => front.fade(0.1),
                };
                p.rounded(ground, color, 6.0);
            }
            let color = match c {
                Control::Close if hover => Color::WHITE,
                _ => front.fade(if hover { 0.85 } else { 0.6 * strength }),
            };
            icon(p, *c, controls.maximized, ground, color);
            ui.hit(r, Target::Control(*c));
        }
    }
}

fn icon(p: &mut Painter, c: Control, maximized: bool, r: Rect, color: Color) {
    let s = p.snap(r.center(9.0, 9.0));
    match c {
        Control::Menu => {
            for y in [-4.0, 0.0, 4.0] {
                p.rect(Rect::new(s.x - 1.0, s.y + 4.0 + y, 11.0, 1.0), color);
            }
        }
        Control::Minimize => p.rect(Rect::new(s.x, s.y + 5.0, s.w, 1.0), color),
        Control::Maximize if maximized => {
            p.outline(Rect::new(s.x, s.y + 2.0, s.w - 2.0, s.h - 2.0), color, 1.5, 1.0);
            p.rect(Rect::new(s.x + 3.0, s.y, s.w - 3.0, 1.0), color);
            p.rect(Rect::new(s.right() - 1.0, s.y, 1.0, s.h - 3.0), color);
        }
        Control::Maximize => p.outline(s, color, 1.5, 1.0),
        Control::Close => paint::cross(p, r, color),
    }
}
