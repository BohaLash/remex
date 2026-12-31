//! The state of one window's interface, and what the mouse does.

use crate::controls::{self, Control, Controls};
use crate::float::{Menu, Question};
use crate::paint::{Animations, Painter};
use crate::scene::{Backend, Instance, Rect, Scene};
use crate::text::{self, ViewCache};
use crate::{chrome, overlay, panel};
use remex_config::{Map, Value};
use remex_editor::keymap::mods;
use remex_editor::window::Focus;
use remex_editor::{App, Region, Selection, ViewId, WindowId};
use remex_theme::{Attrs, Color};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Where a link is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Popup,
    Phantom(ViewId, u64),
    Page(ViewId),
}

/// What is at a place of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Stops events from reaching what is below.
    Nothing,
    Text(ViewId),
    /// A document instead of text.
    Page(ViewId),
    Gutter(ViewId),
    Fold(ViewId, usize),
    Minimap(ViewId),
    ScrollV(ViewId),
    ScrollH(ViewId),
    Tab(usize, ViewId),
    TabClose(ViewId),
    Tabs(usize),
    /// The top of the window where there are no tabs.
    TitleBar,
    /// A button of the window itself.
    Control(Control),
    /// An item of a menu: how deep the menu is, and which one.
    MenuRow(usize, usize),
    /// A button below a question.
    Answer(usize),
    /// The icon of the file in the title bar, to drag it to other apps.
    FileIcon(PathBuf),
    SideBar,
    SideRow(PathBuf, bool),
    SideScroll,
    SideEdge,
    PanelEdge,
    /// Line between groups: whether it is vertical, and its index.
    Split(bool, usize),
    Command(&'static str, Value),
    OverlayRow(usize),
    OverlayScroll,
    CompletionRow(usize),
    CompletionScroll,
    Link(Source, std::rc::Rc<crate::html::Link>),
    Popup,
    /// Outside of an overlay: closes it.
    Outside,
}

fn button_is_left(held: Option<(Button, u8)>) -> bool {
    held.is_some_and(|h| h.0 == Button::Left)
}

/// How far the wheel turns for one command, in points.
const WHEEL_STEP: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl Button {
    /// The name in mouse maps ends with this number.
    fn number(self) -> usize {
        match self {
            Button::Left => 1,
            Button::Right => 2,
            Button::Middle => 3,
            Button::Back => 4,
            Button::Forward => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Text,
    Hand,
    ResizeH,
    ResizeV,
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    /// Extends the selection. The regions before are kept, or cut.
    Select {
        view: ViewId,
        by: By,
        origin: Region,
        before: Vec<Region>,
        subtract: bool,
    },
    /// Column selection between two points in the text.
    Columns {
        view: ViewId,
        from: (f32, f64),
        before: Vec<Region>,
    },
    /// Selected text that is dragged somewhere else.
    Text {
        view: ViewId,
        moved: bool,
    },
    Lines {
        view: ViewId,
        from: usize,
    },
    ScrollV {
        view: ViewId,
        grab: f32,
    },
    ScrollH {
        view: ViewId,
        grab: f32,
    },
    Minimap {
        view: ViewId,
        grab: f64,
    },
    SideScroll {
        grab: f32,
    },
    OverlayScroll {
        grab: f32,
    },
    SideEdge {
        grab: f32,
    },
    PanelEdge {
        grab: f32,
    },
    Split {
        vertical: bool,
        index: usize,
    },
    Tab(DraggedTab),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DraggedTab {
    pub view: ViewId,
    /// Where the mouse holds it, from its corner.
    pub grab: (f32, f32),
    start: (f32, f32),
    /// Whether it was more than a click.
    pub moved: bool,
}

/// Where the tabs of a group are.
pub(crate) struct TabRow {
    pub bar: Rect,
    /// The part of the bar that has the tabs.
    pub strip: Rect,
    pub overlap: f32,
    /// Tabs with their widths. A preview at the end has no place of its own.
    pub tabs: Vec<(ViewId, f32)>,
    pub movable: usize,
}

impl TabRow {
    /// A place on the screen as a distance from the first tab, for a tab that
    /// may not leave the strip.
    pub fn position(&self, x: f32, scroll: f32, width: f32) -> f32 {
        x.min(self.strip.right() - width).max(self.strip.x) - self.strip.x + scroll
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Characters,
    Words,
    Lines,
}

/// The carets in the scene, so that they can blink without a new scene.
pub(crate) struct Carets {
    /// Shapes of the scene.
    pub shapes: Range<usize>,
    /// How opaque the shapes are when they are fully visible.
    pub opacity: Vec<f32>,
    pub style: String,
}

/// What carets do that are not part of the scene.
pub struct Blink {
    pub visible: bool,
    /// How long it takes until they are.
    pub fade: Duration,
    /// When to ask again.
    pub next: Option<Duration>,
}

/// How long carets stay as they are, and how long they take to change.
const HOLD: f32 = 0.55;
const FADE: f32 = 0.12;

/// Nobody watches a caret for minutes, and it costs energy.
fn is_solid(style: &str, seconds: f32) -> bool {
    style == "solid" || seconds > 30.0
}

pub struct Ui {
    pub window: WindowId,
    pub size: (f32, f32),
    pub scale: f32,
    /// Is this the window that gets keys?
    pub key: bool,
    pub scene: Scene,
    animations: Animations,
    pub(crate) hits: Vec<(Rect, Target)>,
    pub(crate) mouse: Option<(f32, f32)>,
    /// The link under the mouse that has a title, and since when it is.
    tip: Option<(String, Instant)>,
    drag: Option<Drag>,
    /// A button is held, with these keys.
    held: Option<(Button, u8)>,
    /// The mouse was used after the keyboard.
    pub by_mouse: bool,
    /// The group and place of a tab before it was dragged.
    tab_from: Option<(usize, usize)>,
    /// What was selected in the side bar when it was drawn.
    pub(crate) side_shown: Option<std::path::PathBuf>,
    /// What runs when the button goes up.
    on_release: Option<(ViewId, String, Value)>,
    /// Steps of the wheel that no command got yet.
    wheel: f32,
    pub(crate) views: HashMap<ViewId, ViewCache>,
    /// Something moves by itself and needs the next frame.
    pub(crate) moving: bool,
    /// When something on the screen went to another place last.
    shifted: Option<Instant>,
    wake: Option<Duration>,
    /// When something other than the carets has to change.
    due: Option<Instant>,
    pub(crate) carets: Option<Carets>,
    last: Option<Instant>,
    /// Horizontal scroll of the tabs in each group.
    pub(crate) tab_scroll: Vec<f32>,
    /// Active tabs shown last, to scroll to a tab only when it changes.
    pub(crate) tab_shown: Vec<Option<ViewId>>,
    pub(crate) tab_rows: Vec<TabRow>,
    /// Where tabs are that move to their place after one was dragged.
    pub(crate) tab_slides: HashMap<ViewId, f32>,
    /// Where thumbs of scroll bars are, and when they moved.
    thumbs: Vec<(Target, Rect, Rect, f32, Instant)>,
    /// Text rows that fit into the overlay.
    pub(crate) overlay_rows: usize,
    pub(crate) completion_scroll: usize,
    pub(crate) overlay_selected: Option<usize>,
    pub(crate) completion_selected: Option<usize>,
    /// Areas on top of the window in the last frame.
    pub(crate) covers: Vec<Rect>,
    last_click: Option<(Instant, f32, f32)>,
    /// Where the groups of tabs are drawn.
    pub(crate) content: Rect,
    title_color: Color,
    /// Height of the title bar, which the tabs share with the buttons of the
    /// window, and where these buttons end. Zero if there is none.
    pub title_bar: (f32, f32),
    /// The buttons of the window, if it draws them itself.
    pub controls: Controls,
    pub(crate) menu: Option<Menu>,
    pub(crate) questions: Vec<Question>,
    /// What a button went down on, if it does something when it goes up.
    pressed: Option<Target>,
}

impl Ui {
    pub fn new(window: WindowId) -> Ui {
        Ui {
            window,
            size: (800.0, 600.0),
            scale: 1.0,
            key: true,
            scene: Scene::default(),
            animations: Animations::default(),
            hits: vec![],
            mouse: None,
            tip: None,
            drag: None,
            held: None,
            by_mouse: false,
            tab_from: None,
            side_shown: None,
            on_release: None,
            wheel: 0.0,
            views: HashMap::new(),
            moving: false,
            shifted: None,
            wake: None,
            due: None,
            carets: None,
            last: None,
            tab_scroll: vec![],
            tab_shown: vec![],
            tab_rows: vec![],
            tab_slides: HashMap::new(),
            thumbs: vec![],
            overlay_rows: 10,
            completion_scroll: 0,
            overlay_selected: None,
            completion_selected: None,
            covers: vec![],
            last_click: None,
            content: Rect::default(),
            title_color: Color::BLACK,
            title_bar: (0.0, 0.0),
            controls: Controls::default(),
            menu: None,
            questions: vec![],
            pressed: None,
        }
    }

    /// Does something move by itself right now?
    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// Does something large move, by itself or with the mouse? Then halves of two
    /// frames must not be on the screen. This includes a moment after it, when
    /// the last of these frames may still be on their way.
    pub fn is_scrolling(&self) -> bool {
        self.shifted.is_some_and(|t| t.elapsed() < Duration::from_millis(150))
    }

    /// The contents of a view are drawn at this place.
    pub(crate) fn placed(&mut self, view: ViewId, at: (f32, f64)) {
        let before = self.views.entry(view).or_default().place.replace(at);
        if before.is_some_and(|b| b != at) {
            self.shifted = Some(Instant::now());
        }
    }

    pub fn mouse_position(&self) -> Option<(f32, f32)> {
        self.mouse
    }

    /// Can the window be moved from here?
    pub fn is_title_bar(&self, at: (f32, f32)) -> bool {
        at.1 < self.title_bar.0 && matches!(self.target(at), Some((_, Target::Tabs(_) | Target::TitleBar)))
    }

    /// Nothing but the title is at the top, without any tabs.
    pub fn is_plain_title_bar(&self, at: (f32, f32)) -> bool {
        self.is_title_bar(at) && matches!(self.target(at), Some((_, Target::TitleBar)))
    }

    /// Where tabs start that are next to the buttons of the window.
    pub fn after_buttons(&self, app: &App) -> f32 {
        let icon = if chrome::shows_file_icon(app) { chrome::FILE_ICON } else { 0.0 };
        self.title_bar.1 + icon
    }

    /// The file whose icon is here.
    pub fn file_at(&self, at: (f32, f32)) -> Option<PathBuf> {
        match self.target(at) {
            Some((_, Target::FileIcon(file))) => Some(file),
            _ => None,
        }
    }

    /// The color for the title bar of the window.
    pub fn title_color(&self) -> Color {
        self.title_color
    }

    pub(crate) fn hit(&mut self, r: Rect, t: Target) {
        self.hits.push((r, t));
    }

    /// Asks to be drawn again after a while.
    pub(crate) fn wake_in(&mut self, after: Duration) {
        self.wake = Some(self.wake.map_or(after, |w| w.min(after)));
    }

    pub(crate) fn drags_minimap(&self, v: ViewId) -> bool {
        matches!(self.drag, Some(Drag::Minimap { view, .. }) if view == v)
    }

    /// Opacity of the carets some time after the last movement, and when it
    /// changes.
    fn caret_alpha(style: &str, since: Duration) -> (f32, Option<Duration>) {
        let t = since.as_secs_f32();
        if is_solid(style, t) {
            return (1.0, None);
        }
        let phase = (t / HOLD) as u32;
        let inside = t % HOLD;
        let on = phase.is_multiple_of(2);
        if style == "blink" {
            let next = Duration::from_secs_f32(HOLD - inside + 0.005);
            return (if on { 1.0 } else { 0.0 }, Some(next));
        }
        if phase > 0 && inside < FADE {
            let k = inside / FADE;
            return (if on { k } else { 1.0 - k }, Some(Duration::from_millis(30)));
        }
        (if on { 1.0 } else { 0.0 }, Some(Duration::from_secs_f32(HOLD - inside + 0.002)))
    }

    /// Gives the carets in the scene their opacity for now. Returns when it
    /// changes.
    fn fade_carets(&mut self, app: &App) -> Option<Duration> {
        let c = self.carets.as_ref()?;
        let (alpha, next) = Ui::caret_alpha(&c.style, app.caret_moved.elapsed());
        for (shape, opacity) in self.scene.instances[c.shapes.clone()].iter_mut().zip(&c.opacity) {
            shape.color[3] = opacity * alpha;
        }
        next
    }

    /// Updates only the carets, if nothing else in the scene is due. Returns
    /// when to draw next, or nothing if the window has to be drawn anew.
    pub fn blink(&mut self, app: &App) -> Option<Duration> {
        if self.moving || self.due.is_some_and(|d| d <= Instant::now()) {
            return None;
        }
        let next = self.fade_carets(app);
        let other = self.due.map(|d| d.saturating_duration_since(Instant::now()));
        next.into_iter().chain(other).min()
    }

    /// Takes the carets out of the scene and returns them, for a platform that
    /// can show them above it without drawing. Nothing happens if something
    /// covers them, or if there are too many.
    pub fn lift_carets(&mut self) -> Option<Vec<Instance>> {
        let shapes = self.carets.as_ref()?.shapes.clone();
        // What can be seen of a shape: left, top, right and bottom.
        let seen = |i: &Instance| {
            let ([x, y, w, h], c) = (i.rect, i.clip);
            [x.max(c[0]), y.max(c[1]), (x + w).min(c[2]), (y + h).min(c[3])]
        };
        let (scene, above) = self.scene.instances.split_at_mut(shapes.end);
        let carets = &mut scene[shapes];
        let meet = |a: [f32; 4], b: [f32; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
        let free = |c: &Instance| !above.iter().any(|a| meet(seen(a), seen(c)));
        if carets.is_empty() || carets.len() > 50 || !carets.iter().all(free) {
            return None;
        }
        let opacity = &self.carets.as_ref()?.opacity;
        let lifted = carets.iter_mut().zip(opacity).map(|(c, opacity)| {
            let [x, y, right, bottom] = seen(c);
            let rect = [x, y, (right - x).max(0.0), (bottom - y).max(0.0)];
            let color = [c.color[0], c.color[1], c.color[2], *opacity];
            c.color[3] = 0.0;
            Instance { rect, color, ..*c }
        });
        Some(lifted.collect())
    }

    /// What the lifted carets do now, or nothing if the window has to be drawn
    /// anew.
    pub fn blink_lifted(&self, app: &App) -> Option<Blink> {
        if self.moving || self.due.is_some_and(|d| d <= Instant::now()) {
            return None;
        }
        let (style, t) = (&self.carets.as_ref()?.style, app.caret_moved.elapsed().as_secs_f32());
        let other = self.due.map(|d| d.saturating_duration_since(Instant::now()));
        let solid = is_solid(style, t);
        let next = (!solid).then(|| Duration::from_secs_f32(HOLD - t % HOLD + 0.002));
        Some(Blink {
            visible: solid || ((t / HOLD) as u32).is_multiple_of(2),
            fade: Duration::from_secs_f32(if style == "blink" { 0.0 } else { FADE }),
            next: next.into_iter().chain(other).min(),
        })
    }

    /// Draws the window into `scene`. Returns when to draw it next, if
    /// nothing else happens.
    pub fn draw(&mut self, app: &mut App, backend: &dyn Backend) -> Option<Duration> {
        let now = Instant::now();
        // After a pause animations begin anew instead of jumping.
        let seconds = self.last.map_or(0.0, |l| (now - l).as_secs_f32()).min(1.0 / 30.0);
        self.last = Some(now);
        loop {
            let generation = backend.generation();
            self.frame(app, backend, seconds);
            if backend.generation() == generation {
                break;
            }
            // The atlas was full and had to be emptied halfway through.
        }
        self.due = self.wake.map(|w| Instant::now() + w);
        let carets = self.fade_carets(app);
        if self.moving { Some(Duration::ZERO) } else { self.wake.into_iter().chain(carets).min() }
    }

    fn frame(&mut self, app: &mut App, backend: &dyn Backend, seconds: f32) {
        self.asked_select(app);
        self.moving = false;
        self.wake = None;
        self.carets = None;
        self.hits.clear();
        self.tab_rows.clear();
        self.thumbs.retain(|t| t.4.elapsed() < Duration::from_secs(60));
        let mut scene = std::mem::take(&mut self.scene);
        scene.instances.clear();
        let mut animations = std::mem::take(&mut self.animations);
        animations.next_frame(seconds);

        let settings = app.prefs.global();
        let active = app.window(self.window).and_then(|w| w.active_view());
        let scheme = match active {
            Some(v) => text::scheme_of(app, v),
            None => app.prefs.scheme(&settings),
        };
        let theme = app.prefs.theme(&settings, &scheme);
        let packages = app.prefs.packages.clone();
        let brightness = Attrs::brightness(scheme.background());
        let mut p =
            Painter::new(&mut scene, backend, &packages, theme, &mut animations, self.scale, self.size);
        p.scheme_background = scheme.background();
        p.mouse = self.mouse.filter(|_| self.drag.is_none());
        let all = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        // What covers the rest of the window gets the mouse for itself.
        let cover = overlay::cover(self, app);
        if cover.is_some_and(|c| p.mouse.is_some_and(|m| c.contains(m))) {
            p.mouse = None;
        }
        p.scene.background = scheme.background();
        let tabs = p.props("tabset_control", brightness);
        let tint = |l: &remex_theme::Layer| l.tint.filter(|_| l.texture.is_none() && l.opacity.target > 0.9);
        let title = p.props("title_bar", brightness);
        let title = title.color("bg").or_else(|| tabs.layers.iter().rev().find_map(tint));
        self.title_color = title.unwrap_or(scheme.background());
        p.node("edit_window", brightness, 0, all, |p, _| {
            let mut r = all;
            let (status, side, free, tabs) =
                app.window(self.window).map_or((true, false, false, true), |w| {
                    (w.status_bar_visible, w.side_bar_visible, w.distraction_free, w.has_tab_bar())
                });
            if status && !free {
                chrome::status_bar(self, p, app, r.cut_bottom(24.0));
            }
            if side && !free {
                let width = app.window(self.window).map_or(0.0, |w| w.side_bar_width).min(self.size.0 * 0.7);
                chrome::side_bar(self, p, app, r.cut_left(width));
            }
            if !tabs && self.title_bar.0 > 0.0 {
                let bar = r.cut_top(self.title_bar.0);
                p.rect(bar, self.title_color);
                self.hit(bar, Target::TitleBar);
            }
            panel::draw(self, p, app, &mut r);
            self.content = r;
            chrome::groups(self, p, app, r);
            if tabs {
                chrome::own_file(self, p, app);
            }
            // The Mac draws the title itself.
            controls::draw(self, p, app, !tabs && cfg!(not(target_os = "macos")));
        });
        p.mouse = self.mouse.filter(|_| self.drag.is_none());
        overlay::draw(self, &mut p, app);
        self.link_tip(&mut p);
        if let Some(edge) = self.hits.iter().position(|h| h.1 == Target::SideEdge) {
            // The edge lies on top of what is next to it.
            let e = self.hits.remove(edge);
            self.hits.push(e);
        }
        self.moving |= p.animations.active;
        if self.dragged_tab().is_none() {
            let rows = &self.tab_rows;
            self.tab_slides.retain(|v, _| rows.iter().any(|r| r.tabs.iter().any(|t| t.0 == *v)));
        }
        // Nothing is kept for tabs that were closed.
        self.views.retain(|v, _| app.views.contains_key(v));
        self.scene = scene;
        self.animations = animations;
        app.parse_in_background();
    }

    /// Shows the title of a link when the mouse stays on it.
    fn link_tip(&mut self, p: &mut Painter) {
        const DELAY: Duration = Duration::from_millis(500);
        let tip = match p.mouse.and_then(|m| self.target(m)) {
            Some((area, Target::Link(_, l))) if !l.title.is_empty() => Some((area, l.title.clone())),
            Some((area, Target::FileIcon(file))) => Some((area, file.display().to_string())),
            _ => None,
        };
        let Some((area, text)) = tip else {
            self.tip = None;
            return;
        };
        let since = match &self.tip {
            Some((t, since)) if *t == text => *since,
            _ => Instant::now(),
        };
        self.tip = Some((text.clone(), since));
        match DELAY.checked_sub(since.elapsed()).filter(|d| !d.is_zero()) {
            Some(rest) => self.wake = Some(self.wake.map_or(rest, |w| w.min(rest))),
            None => overlay::tip(self, p, area, &text),
        }
    }

    /// Draws a scroll bar that fades when it is not used.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn scroll_bar(
        &mut self,
        p: &mut Painter,
        target: Target,
        track: Rect,
        thumb: Rect,
        dark: bool,
        position: f32,
    ) {
        let now = Instant::now();
        let i = self.thumbs.iter().position(|t| t.0 == target);
        let since = match i {
            Some(i) => {
                let t = &mut self.thumbs[i];
                if t.3 != position {
                    (t.3, t.4) = (position, now);
                }
                (t.1, t.2) = (track, thumb);
                t.4.elapsed()
            }
            None => {
                // Not used yet, as if the last time was long ago.
                self.thumbs.push((target.clone(), track, thumb, position, now));
                Duration::ZERO
            }
        };
        self.hit(track, target.clone());
        let held = matches!(
            (&self.drag, &target),
            (Some(Drag::ScrollV { view: a, .. }), Target::ScrollV(b))
            | (Some(Drag::ScrollH { view: a, .. }), Target::ScrollH(b)) if a == b
        ) || matches!((&self.drag, &target), (Some(Drag::SideScroll { .. }), Target::SideScroll));
        let hover = p.hovered(track) || held;
        const HOLD: Duration = Duration::from_millis(900);
        let shown = hover || since < HOLD;
        if since < HOLD {
            self.wake_in(HOLD - since + Duration::from_millis(5));
        }
        let vertical = track.h > track.w;
        let attrs = Attrs::default().with(Attrs::DARK, dark).with(Attrs::HORIZONTAL, !vertical);
        let alpha = if shown { 1.0 } else { 0.0 };
        let props = p.props("puck_control", attrs);
        let color = props.color("color").unwrap_or(if dark { Color::WHITE } else { Color::BLACK });
        let wide = if hover { 7.0 } else { 5.0 };
        let r = if vertical {
            Rect::new(track.right() - wide - 1.0, thumb.y + 1.0, wide, thumb.h - 2.0)
        } else {
            Rect::new(thumb.x + 1.0, track.bottom() - wide - 1.0, thumb.w - 2.0, wide)
        };
        p.rounded(r, color.with_alpha(alpha * if hover { 0.45 } else { 0.28 }), wide / 2.0);
    }

    pub(crate) fn target(&self, at: (f32, f32)) -> Option<(Rect, Target)> {
        self.hits.iter().rev().find(|h| h.0.contains(at)).cloned()
    }

    /// For how many views something is remembered.
    pub fn remembered(&self) -> usize {
        self.views.len()
    }

    pub fn cursor(&self) -> Cursor {
        match &self.drag {
            Some(Drag::Select { .. } | Drag::Columns { .. }) => return Cursor::Text,
            Some(Drag::SideEdge { .. }) => return Cursor::ResizeH,
            Some(Drag::PanelEdge { .. }) => return Cursor::ResizeV,
            Some(Drag::Split { vertical, .. }) => {
                return if *vertical { Cursor::ResizeH } else { Cursor::ResizeV };
            }
            Some(_) => return Cursor::Arrow,
            None => {}
        }
        match self.mouse.and_then(|m| self.target(m)).map(|t| t.1) {
            Some(Target::Text(_)) => Cursor::Text,
            Some(Target::Link(..)) => Cursor::Hand,
            Some(Target::SideEdge | Target::Split(true, _)) => Cursor::ResizeH,
            Some(Target::PanelEdge | Target::Split(false, _)) => Cursor::ResizeV,
            _ => Cursor::Arrow,
        }
    }

    /// Is a button of the mouse down?
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    // Mouse

    /// Rectangle of the text of a view as drawn last.
    fn text_rect(&self, app: &App, v: ViewId) -> Rect {
        let r = self.hits.iter().find(|h| h.1 == Target::Text(v)).map_or(Rect::default(), |h| h.0);
        let gutter = self.hits.iter().find(|h| h.1 == Target::Gutter(v)).map_or(0.0, |h| h.0.w);
        let margin = if gutter > 0.0 { gutter } else { app.view(v).settings.float("margin", 4.0) as f32 };
        Rect::new(r.x + margin, r.y, r.w - margin, r.h)
    }

    fn text_at(&self, app: &App, v: ViewId, (x, y): (f32, f32)) -> usize {
        let r = self.text_rect(app, v);
        app.view(v).hit(&app.buffer(v).rope, x - r.x, y - r.y)
    }

    /// The word or line at a position.
    fn unit(&self, app: &App, v: ViewId, by: By, at: usize) -> Region {
        let rope = &app.buffer(v).rope;
        match by {
            By::Characters => Region::caret(at),
            By::Words => {
                let w = remex_editor::motion::word_at(rope, at, &app.view(v).options);
                if w.is_empty() {
                    Region::new(at, rope.next_char(at).min(rope.line_end(at)))
                } else {
                    Region::new(w.start, w.end)
                }
            }
            By::Lines => Region::new(rope.line_start(at), (rope.line_end(at) + 1).min(rope.len())),
        }
    }

    pub fn mouse_down(&mut self, app: &mut App, at: (f32, f32), button: Button, clicks: usize, held: u8) {
        self.mouse = Some(at);
        self.held = Some((button, held));
        self.by_mouse = true;
        self.on_release = None;
        app.active_window = Some(self.window);
        app.redraw = true;
        app.pending_keys.clear();
        let found = self.target(at);
        self.pressed = found.as_ref().map(|t| t.1.clone());
        if self.takes_keys() && self.press_float(app, &self.pressed.clone()) {
            self.held = None;
            return;
        }
        let Some((area, target)) = found else { return };
        let w = self.window;
        if !matches!(target, Target::CompletionRow(_) | Target::CompletionScroll) {
            app.completions.hide();
        }
        if !matches!(target, Target::Popup | Target::Link(..)) {
            app.hide_popup();
        }
        let in_overlay = matches!(target, Target::OverlayRow(_) | Target::OverlayScroll | Target::Nothing)
            || matches!(target, Target::Text(v) if app.window(w).is_some_and(|w| w.overlay.as_ref().is_some_and(|o| o.input == v)));
        if !in_overlay && app.window(w).is_some_and(|w| w.overlay.is_some()) {
            app.run_in(Some(w), None, "hide_overlay", &Value::Null);
            return;
        }
        if let Target::Text(v) = target {
            self.focus(app, v);
            if self.press_mapped(app, v, at, button, clicks, held) {
                return;
            }
        }
        // A click with the control key is one with the right button on macOS.
        let right = cfg!(target_os = "macos") && button == Button::Left && held & mods::CTRL != 0;
        let button = if right { Button::Right } else { button };
        if matches!(button, Button::Back | Button::Forward) {
            let name = if button == Button::Back { "prev_view" } else { "next_view" };
            app.run_in(Some(w), None, name, &Value::Null);
            return;
        }
        match target {
            Target::Text(v) => self.press_text(app, v, at, button, clicks, held),
            Target::Page(v) => self.focus(app, v),
            Target::Gutter(v) if button == Button::Left => {
                self.focus(app, v);
                let from = self.text_at(app, v, (self.text_rect(app, v).x, at.1));
                let line = self.unit(app, v, By::Lines, from);
                app.select(v, vec![line]);
                self.drag = Some(Drag::Lines { view: v, from });
            }
            Target::Fold(v, start) => {
                self.focus(app, v);
                remex_editor::cmd_fold::toggle_at(app, v, start);
            }
            Target::Minimap(v) => {
                let (top, view_y, view_h) = text::minimap_scroll(app, v, area.h);
                let y = f64::from(at.1 - area.y);
                let inside = y >= view_y && y <= view_y + view_h;
                let grab = if inside { y - view_y } else { view_h / 2.0 };
                self.drag = Some(Drag::Minimap { view: v, grab });
                if !inside {
                    self.drag_minimap(app, v, y, grab, area.h, Some(top));
                }
            }
            Target::ScrollV(v) => {
                let thumb = self.thumb(&target);
                let grab = if thumb.contains(at) { at.1 - thumb.y } else { thumb.h / 2.0 };
                self.drag = Some(Drag::ScrollV { view: v, grab });
                self.mouse_move(app, at);
            }
            Target::ScrollH(v) => {
                let thumb = self.thumb(&target);
                let grab = if thumb.contains(at) { at.0 - thumb.x } else { thumb.w / 2.0 };
                self.drag = Some(Drag::ScrollH { view: v, grab });
                self.mouse_move(app, at);
            }
            Target::SideScroll | Target::OverlayScroll => {
                let thumb = self.thumb(&target);
                let grab = if thumb.contains(at) { at.1 - thumb.y } else { thumb.h / 2.0 };
                self.drag = Some(match target {
                    Target::SideScroll => Drag::SideScroll { grab },
                    _ => Drag::OverlayScroll { grab },
                });
                self.mouse_move(app, at);
            }
            Target::Tab(g, v) => match button {
                Button::Left if held & (mods::SUPER | mods::CTRL) != 0 => {
                    // Shows several files side by side.
                    if let Some(w) = app.window_mut(w) {
                        let s = &mut w.groups[g].selected;
                        if s.contains(&v) && s.len() > 1 {
                            s.retain(|x| *x != v)
                        } else if !s.contains(&v) {
                            s.push(v)
                        }
                        let active = w.groups[g].active;
                        if active.is_none_or(|a| !w.groups[g].selected.contains(&a)) {
                            w.groups[g].active = w.groups[g].selected.first().copied();
                        }
                    }
                }
                Button::Left => {
                    if let Some(w) = app.window_mut(w) {
                        w.groups[g].selected = vec![v];
                    }
                    app.activate(w, v);
                    if clicks == 2 {
                        self.keep(app, v);
                    }
                    let grab = (at.0 - area.x, at.1 - area.y);
                    self.tab_from = app.window(w).and_then(|w| {
                        let g = w.group_of(v)?;
                        Some((g, w.groups[g].tabs.iter().position(|t| *t == v)?))
                    });
                    self.drag = Some(Drag::Tab(DraggedTab { view: v, grab, start: at, moved: false }));
                }
                Button::Middle => app.close_views(vec![v], Box::new(|_| {})),
                Button::Right => {
                    app.activate(w, v);
                    app.effects.push(remex_editor::Effect::ContextMenu(w, "Tab Context".into()));
                }
                Button::Back | Button::Forward => {}
            },
            Target::TabClose(v) if button == Button::Right => {
                app.activate(w, v);
                app.effects.push(remex_editor::Effect::ContextMenu(w, "Tab Context".into()));
            }
            Target::TabClose(v) => app.close_views(vec![v], Box::new(|_| {})),
            Target::Tabs(g) => {
                if let Some(w) = app.window_mut(w) {
                    w.active_group = g;
                }
                if clicks == 2 && button == Button::Left {
                    app.new_file(w);
                }
            }
            Target::SideRow(path, is_dir) => self.press_side_row(app, path, is_dir, button, clicks),
            Target::SideBar => app.focus_tabs(w),
            Target::SideEdge => self.drag = Some(Drag::SideEdge { grab: at.0 - area.center(0.0, 0.0).x }),
            Target::PanelEdge => self.drag = Some(Drag::PanelEdge { grab: at.1 - area.center(0.0, 0.0).y }),
            Target::Split(vertical, index) => self.drag = Some(Drag::Split { vertical, index }),
            Target::Command(name, args) if button == Button::Left => {
                app.run_in(Some(w), None, name, &args);
            }
            Target::OverlayRow(i) => {
                if let Some(o) = app.window_mut(w).and_then(|w| w.overlay.as_mut()) {
                    o.selected = i;
                }
                remex_editor::quick::accept(app, w, held & mods::SUPER != 0);
            }
            Target::CompletionRow(i) => {
                app.completions.selected = i;
                if let Some(v) = app.completions.view() {
                    app.run_text(v, "commit_completion", &Value::Null);
                }
            }
            Target::Control(Control::Menu) => self.use_control(app, Control::Menu),
            Target::Link(from, link) => self.follow(app, from, &link.href),
            _ => {}
        }
    }

    fn follow(&self, app: &mut App, from: Source, href: &str) {
        let open = |app: &mut App| match href.strip_prefix("subl:") {
            // A command, and maybe its arguments.
            Some(command) => {
                let (name, args) = command.split_once(' ').unwrap_or((command, ""));
                let args = remex_config::json::parse(args).unwrap_or_default();
                app.run_in(Some(self.window), None, name, &args);
            }
            None => app.effects.push(remex_editor::Effect::OpenUrl(href.to_owned())),
        };
        match from {
            Source::Page(v) => {
                let page = app.views.get(&v).and_then(|v| v.page.as_ref());
                match (page.and_then(|p| p.on_navigate.clone()), href.strip_prefix('#')) {
                    (Some(f), _) => f(app, href),
                    (None, Some(id)) => app.show_in_page(v, id, true),
                    (None, None) => open(app),
                }
            }
            Source::Popup => match app.popup.as_ref().and_then(|p| p.on_navigate.clone()) {
                Some(f) => f(app, href),
                None => open(app),
            },
            Source::Phantom(v, id) => {
                let phantom = app.views.get(&v).and_then(|v| v.phantoms().iter().find(|p| p.id == id));
                match phantom.map(|p| p.on_navigate.clone()) {
                    Some(Some(f)) => f(app, id, href),
                    Some(None) => open(app),
                    None => {}
                }
            }
        }
    }

    /// Makes a preview a normal tab.
    fn keep(&self, app: &mut App, v: ViewId) {
        if let Some(g) =
            app.window_mut(self.window).and_then(|w| w.groups.iter_mut().find(|g| g.transient == Some(v)))
        {
            g.transient = None;
            g.tabs.push(v);
        }
    }

    fn press_side_row(&mut self, app: &mut App, path: PathBuf, is_dir: bool, button: Button, clicks: usize) {
        let w = self.window;
        let filters = app.filters(w);
        let Some(window) = app.window_mut(w) else { return };
        window.side_bar.selected = Some(path.clone());
        if button == Button::Right {
            window.focus = Focus::SideBar;
            return app.effects.push(remex_editor::Effect::ContextMenu(w, "Side Bar".into()));
        }
        if is_dir {
            window.side_bar.toggle(&path, &filters);
            window.focus = Focus::SideBar;
            return;
        }
        let transient = clicks < 2 && app.prefs.global().bool("preview_on_click", true);
        let flags = remex_editor::files::OpenFlags { transient, ..Default::default() };
        app.open_file(w, &path, flags);
    }

    fn focus(&self, app: &mut App, v: ViewId) {
        let w = self.window;
        let Some(window) = app.window_mut(w) else { return };
        if window.group_of(v).is_some() {
            if window.active_view() != Some(v) {
                app.activate(w, v);
            }
            app.focus_tabs(w);
        } else if let Some((name, _)) = window.widgets.iter().find(|(_, x)| **x == v) {
            window.panel_input.clone_from(name);
            window.focus = Focus::Panel;
        }
        app.redraw = true;
    }

    /// Does what a package wants for this click, if any does.
    fn press_mapped(
        &mut self,
        app: &mut App,
        v: ViewId,
        at: (f32, f32),
        button: Button,
        clicks: usize,
        held: u8,
    ) -> bool {
        let Some(b) = app.mouse_binding(&format!("button{}", button.number()), held, clicks) else {
            return false;
        };
        self.on_release = b.release.map(|(name, args)| (v, name, args));
        match b.press {
            Some((name, args)) if name == "drag_select" => self.start_select(app, v, at, &args),
            Some((name, args)) => self.run_with_event(app, v, at, &name, args),
            None => {}
        }
        self.asked_select(app);
        true
    }

    /// Runs a command that can ask where the mouse is.
    fn run_with_event(&self, app: &mut App, v: ViewId, at: (f32, f32), name: &str, args: Value) {
        let (button, held) = self.held.unwrap_or((Button::Left, 0));
        let mut keys = Map::new();
        let primary = if cfg!(target_os = "macos") { mods::SUPER } else { mods::CTRL };
        for (bit, name) in [
            (primary, "primary"),
            (mods::SUPER, "super"),
            (mods::CTRL, "ctrl"),
            (mods::ALT, "alt"),
            (mods::SHIFT, "shift"),
        ] {
            if held & bit != 0 {
                keys.insert(name, true);
            }
        }
        let mut event = Map::new();
        event.insert("button", button.number() as i64);
        event.insert("x", f64::from(at.0));
        event.insert("y", f64::from(at.1));
        event.insert("modifier_keys", Value::Object(keys));
        let mut args = if let Value::Object(m) = args { m } else { Map::new() };
        args.insert("event", Value::Object(event));
        app.run_in(Some(self.window), Some(v), name, &Value::Object(args));
    }

    /// Selects with the mouse if a command asked for it.
    fn asked_select(&mut self, app: &mut App) {
        let shown = |v: &ViewId| self.hits.iter().any(|h| h.1 == Target::Text(*v));
        let Some((v, args)) = app.drag_select.take_if(|d| shown(&d.0)) else { return };
        let number = |k: &str| Some(args.get("event")?.get(k)?.as_f64()? as f32);
        let Some(at) = number("x").zip(number("y")).or(self.mouse) else { return };
        self.start_select(app, v, at, &args);
        if self.held.is_none() {
            self.drag = None;
        }
    }

    fn press_text(
        &mut self,
        app: &mut App,
        v: ViewId,
        at: (f32, f32),
        button: Button,
        clicks: usize,
        held: u8,
    ) {
        let pos = self.text_at(app, v, at);
        let on_selection = is_selected(app, v, pos);
        // Many desktops keep the alt key for themselves.
        let columns = cfg!(not(target_os = "macos")) && button == Button::Right && held & mods::SHIFT != 0;
        if button == Button::Right && !columns {
            if !on_selection {
                app.select(v, vec![Region::caret(pos)]);
            }
            let menu = if app.view(v).is_widget() { "Widget Context" } else { "Context" };
            return app.effects.push(remex_editor::Effect::ContextMenu(self.window, menu.into()));
        }
        if cfg!(not(target_os = "macos")) && button == Button::Middle && held == 0 {
            app.select(v, vec![Region::caret(pos)]);
            app.run_text(v, "paste_selection_clipboard", &Value::Null);
            return;
        }
        let output = app.view(v).element.as_deref().is_some_and(|e| e.starts_with("output."));
        let results = output || app.buffer(v).syntax().ends_with("Find Results.sublime-syntax");
        if clicks == 2 && results {
            app.select(v, vec![Region::caret(pos)]);
            if let Some(w) = app.window_mut(self.window) {
                w.results_view = Some(v);
            }
            app.run_in(Some(self.window), None, "open_result", &Value::Null);
            return;
        }
        let column = held & mods::ALT != 0 || button == Button::Middle || columns;
        let by = match clicks {
            _ if column => "columns",
            0 | 1 => "characters",
            2 => "words",
            _ => "lines",
        };
        // The command key adds a cursor on macOS, elsewhere it is control.
        let add = held & (if cfg!(target_os = "macos") { mods::SUPER } else { mods::CTRL }) != 0;
        let shift = held & mods::SHIFT != 0 && !columns;
        let mut args = Map::new();
        args.insert("by", by);
        args.insert("additive", add);
        args.insert("subtractive", add && shift && on_selection && !column);
        args.insert("extend", shift && !add);
        self.start_select(app, v, at, &Value::Object(args));
    }

    /// Starts to select text, like the command `drag_select`.
    fn start_select(&mut self, app: &mut App, v: ViewId, at: (f32, f32), args: &Value) {
        let flag = |name| args.bool(name).unwrap_or(false);
        let subtract = flag("subtractive");
        let add = flag("additive") || subtract;
        let pos = self.text_at(app, v, at);
        let selection = app.view(v).selection.clone();
        let r = self.text_rect(app, v);
        let by = match args.str("by").unwrap_or("characters") {
            "columns" => None,
            "words" => Some(By::Words),
            "lines" => Some(By::Lines),
            _ => Some(By::Characters),
        };
        let Some(by) = by else {
            let from = (at.0 - r.x + app.view(v).scroll.0, f64::from(at.1 - r.y) + app.view(v).shown_y);
            let before = if add { selection.to_vec() } else { vec![] };
            self.drag = Some(Drag::Columns { view: v, from, before });
            return self.mouse_move(app, at);
        };
        let extend = flag("extend");
        let simple = by == By::Characters && !add && !extend;
        if simple && app.view(v).settings.bool("drag_text", true) && is_selected(app, v, pos) {
            self.drag = Some(Drag::Text { view: v, moved: false });
            return;
        }
        let mut before = if add { selection.to_vec() } else { vec![] };
        if add && by != By::Characters {
            // The first click of a double click added a caret there.
            before.retain(|r| !(r.is_empty() && r.b == pos));
        }
        let origin = if extend { Region::caret(selection.last().a) } else { self.unit(app, v, by, pos) };
        self.drag = Some(Drag::Select { view: v, by, origin, before, subtract });
        self.mouse_move(app, at);
    }

    fn thumb(&self, t: &Target) -> Rect {
        self.thumbs.iter().find(|x| x.0 == *t).map_or(Rect::default(), |x| x.2)
    }

    fn track(&self, t: &Target) -> (Rect, Rect) {
        self.thumbs.iter().find(|x| x.0 == *t).map_or(Default::default(), |x| (x.1, x.2))
    }

    fn drag_minimap(&self, app: &mut App, v: ViewId, y: f64, grab: f64, height: f32, _top: Option<f64>) {
        let view = app.view_mut(v);
        let max = view.max_scroll();
        let ratio = view.row_count() as f64 * 2.0 / view.content_height();
        let content = view.row_count() as f64 * 2.0;
        let shown = f64::from(view.size.1) * ratio;
        // The viewport moves through whichever is smaller.
        let room = (content.min(f64::from(height)) - shown).max(1.0).min((max * ratio).max(1.0));
        view.scroll.1 = ((y - grab) / room).clamp(0.0, 1.0) * max;
        view.shown_y = view.scroll.1;
    }

    pub fn mouse_move(&mut self, app: &mut App, at: (f32, f32)) {
        self.mouse = Some(at);
        app.redraw = true;
        self.menu_mouse(at);
        let Some(mut drag) = self.drag.take() else { return };
        if !matches!(drag, Drag::Select { .. } | Drag::Columns { .. } | Drag::Text { .. }) {
            self.shifted = Some(Instant::now());
        }
        match &mut drag {
            Drag::Select { view, by, origin, before, subtract } if app.views.contains_key(view) => {
                let v = *view;
                let r = self.text_rect(app, v);
                self.auto_scroll(app, v, at, r);
                let pos = self.text_at(app, v, at);
                let unit = self.unit(app, v, *by, pos);
                let region = match *by {
                    By::Characters => Region::new(origin.a, pos),
                    _ if unit.b <= origin.a => Region::new(origin.b, unit.a),
                    _ => Region::new(origin.a, unit.b.max(origin.b)),
                };
                let mut all = before.clone();
                if *subtract {
                    all = all.iter().flat_map(|r| cut(r, &region)).collect();
                    if all.is_empty() {
                        all.push(Region::caret(pos));
                    }
                } else {
                    all.retain(|r| r.end() < region.begin() || r.begin() > region.end());
                    all.push(region);
                }
                app.set_selection(v, Selection::new(all));
            }
            Drag::Lines { view, from } if app.views.contains_key(view) => {
                let v = *view;
                let r = self.text_rect(app, v);
                self.auto_scroll(app, v, at, r);
                let to = self.text_at(app, v, (r.x, at.1));
                let (a, b) = (self.unit(app, v, By::Lines, *from), self.unit(app, v, By::Lines, to));
                let region = if to < *from { Region::new(a.b, b.a) } else { Region::new(a.a, b.b) };
                app.select(v, vec![region]);
            }
            Drag::Columns { view, from, before } if app.views.contains_key(view) => {
                let v = *view;
                let r = self.text_rect(app, v);
                self.auto_scroll(app, v, at, r);
                let view = app.view(v);
                let rope = &app.buffer(v).rope;
                let to = (at.0 - r.x + view.scroll.0, f64::from(at.1 - r.y) + view.shown_y);
                let row = |y: f64| (view.row_at(y.max(0.0)) as usize).min(view.row_count() - 1);
                let (first, last) = (row(from.1), row(to.1));
                let rows = first.min(last)..=first.max(last);
                let mut all: Vec<Region> = rows
                    .take(100_000)
                    .map(|row| {
                        Region::new(
                            view.hit_row(rope, row, from.0, false),
                            view.hit_row(rope, row, to.0, false),
                        )
                    })
                    .collect();
                // Lines that are too short only count if all are.
                if all.iter().any(|r| !r.is_empty()) {
                    all.retain(|r| !r.is_empty());
                }
                all.extend(before.iter().copied());
                app.set_selection(v, Selection::new(all));
            }
            Drag::Text { view, moved } if app.views.contains_key(view) => {
                *moved |= !app.view(*view).selection.iter().any(|r| r.contains(self.text_at(app, *view, at)));
                if !self.is_text(*view, at) {
                    app.view_mut(*view).regions.remove("drop_target");
                } else if *moved {
                    let pos = self.text_at(app, *view, at);
                    let caret = remex_editor::view::RegionSet {
                        regions: vec![Region::caret(pos)],
                        scope: "region.accent".into(),
                        flags: remex_editor::view::region_flags::DRAW_EMPTY,
                        ..Default::default()
                    };
                    app.view_mut(*view).regions.insert("drop_target".into(), caret);
                }
            }
            Drag::ScrollV { view, grab } if app.views.contains_key(view) => {
                let (track, thumb) = self.track(&Target::ScrollV(*view));
                let share = (at.1 - *grab - track.y) / (track.h - thumb.h).max(1.0);
                let v = app.view_mut(*view);
                v.scroll.1 = f64::from(share.clamp(0.0, 1.0)) * v.max_scroll();
                v.shown_y = v.scroll.1;
            }
            Drag::ScrollH { view, grab } if app.views.contains_key(view) => {
                let (track, thumb) = self.track(&Target::ScrollH(*view));
                let share = (at.0 - *grab - track.x) / (track.w - thumb.w).max(1.0);
                let v = app.view_mut(*view);
                v.scroll.0 = share.clamp(0.0, 1.0) * (v.content_width() + 30.0 - v.size.0).max(0.0);
            }
            Drag::Minimap { view, grab } if app.views.contains_key(view) => {
                let area = self.hits.iter().find(|h| h.1 == Target::Minimap(*view)).map(|h| h.0);
                if let Some(a) = area {
                    self.drag_minimap(app, *view, f64::from(at.1 - a.y), *grab, a.h, None);
                }
            }
            Drag::SideScroll { grab } => {
                let (track, thumb) = self.track(&Target::SideScroll);
                let share = (at.1 - *grab - track.y) / (track.h - thumb.h).max(1.0);
                if let Some(w) = app.window_mut(self.window) {
                    w.side_bar.scroll = chrome::SHARE + f64::from(share.clamp(0.0, 1.0));
                }
            }
            Drag::OverlayScroll { grab } => {
                let (track, thumb) = self.track(&Target::OverlayScroll);
                let share = (at.1 - *grab - track.y) / (track.h - thumb.h).max(1.0);
                let rows = self.overlay_rows;
                if let Some(o) = app.window_mut(self.window).and_then(|w| w.overlay.as_mut()) {
                    o.scroll = (share.clamp(0.0, 1.0) * o.rows.len().saturating_sub(rows) as f32).round();
                }
            }
            Drag::SideEdge { grab } => {
                if let Some(w) = app.window_mut(self.window) {
                    w.side_bar_width = (at.0 - *grab).min(self.size.0 * 0.7).max(80.0);
                }
            }
            Drag::PanelEdge { grab } => {
                let bottom = self.content.bottom();
                let panel = app.window(self.window).map_or(0.0, |w| w.panel_height);
                if let Some(w) = app.window_mut(self.window) {
                    w.panel_height = (panel + bottom - at.1 + *grab).min(self.size.1 * 0.8).max(50.0);
                }
            }
            Drag::Split { vertical, index } => {
                let c = self.content;
                let share = if *vertical { (at.0 - c.x) / c.w } else { (at.1 - c.y) / c.h };
                if let Some(w) = app.window_mut(self.window) {
                    let lines = if *vertical { &mut w.layout.cols } else { &mut w.layout.rows };
                    let i = *index;
                    if i > 0 && i + 1 < lines.len() {
                        lines[i] = share.min(lines[i + 1] - 0.05).max(lines[i - 1] + 0.05);
                    }
                }
            }
            Drag::Tab(d) if app.views.contains_key(&d.view) => {
                if !d.moved && (at.0 - d.start.0).abs().max((at.1 - d.start.1).abs()) > 4.0 {
                    d.moved = true;
                    self.keep(app, d.view);
                    self.remember_tabs();
                    // The press may have scrolled the tab.
                    d.grab.0 = self.grab_of(d.view, d.start.0).unwrap_or(d.grab.0);
                }
                if d.moved {
                    self.drag_tab(app, d.view, at, d.grab.0);
                }
            }
            _ => return,
        }
        self.drag = Some(drag);
    }

    /// The tabs near a place. They do not end at once below the bar, so that a
    /// tab is not torn off by accident.
    fn tab_row_near(&self, at: (f32, f32)) -> Option<usize> {
        let near = |r: &Rect| r.inset([-40.0, -30.0, -40.0, -30.0]).contains(at);
        let inside = self.tab_rows.iter().position(|r| r.bar.contains(at));
        inside.or_else(|| self.tab_rows.iter().position(|r| near(&r.bar)))
    }

    /// Puts a dragged tab where the mouse is.
    fn drag_tab(&mut self, app: &mut App, v: ViewId, at: (f32, f32), grab: f32) {
        let Some(g) = self.tab_row_near(at) else { return };
        let row = &self.tab_rows[g];
        let width = self.tab_rows.iter().flat_map(|r| &r.tabs).find(|t| t.0 == v).map_or(100.0, |t| t.1);
        let x = row.position(at.0 - grab, self.tab_scroll.get(g).copied().unwrap_or(0.0), width);
        // It goes to the nearest place among the others.
        let (mut index, mut nearest, mut place) = (0, f32::MAX, 0.0);
        let others = row.tabs[..row.movable].iter().filter(|t| t.0 != v).map(|t| t.1);
        for (i, w) in others.chain([0.0]).enumerate() {
            if (place - x).abs() < nearest {
                (index, nearest) = (i, (place - x).abs());
            }
            place += w - row.overlap;
        }
        let Some(w) = app.window_mut(self.window) else { return };
        if w.group_of(v) != Some(g) {
            app.move_tab(v, self.window, g, index);
        } else if let Some(i) = w.groups[g].tabs.iter().position(|x| *x == v) {
            w.groups[g].tabs.remove(i);
            w.groups[g].tabs.insert(index, v);
        }
    }

    /// The tab that is held with the mouse.
    pub fn dragged_tab(&self) -> Option<DraggedTab> {
        match self.drag {
            Some(Drag::Tab(d)) => Some(d),
            _ => None,
        }
    }

    /// Goes on with a tab that comes from another window.
    pub fn take_tab(&mut self, app: &mut App, view: ViewId, grab: (f32, f32), at: (f32, f32)) {
        let Some(g) = self.tab_row_near(at) else { return };
        app.move_tab(view, self.window, g, usize::MAX);
        self.drag = Some(Drag::Tab(DraggedTab { view, grab, start: at, moved: true }));
        self.remember_tabs();
        self.mouse_move(app, at);
    }

    /// Lets go of a tab without a change.
    pub fn release_tab(&mut self) {
        (self.drag, self.mouse, self.held) = (None, None, None);
    }

    /// Is a dragged tab so far from all others that it leaves the window?
    pub fn is_tab_out(&self, at: (f32, f32)) -> bool {
        self.dragged_tab().is_some_and(|d| d.moved) && self.tab_row_near(at).is_none()
    }

    /// Can a tab be dropped here?
    pub fn accepts_tab(&self, at: (f32, f32)) -> bool {
        self.tab_rows.iter().any(|r| r.bar.contains(at))
            && matches!(self.target(at), Some((_, Target::Tab(..) | Target::Tabs(_) | Target::TabClose(_))))
    }

    /// The part of the last scene that is in a rectangle, as a scene of its own
    /// that shows what is dragged.
    pub fn picture_of(&self, area: Rect) -> Scene {
        let [l, t, r, b] = [area.x, area.y, area.right(), area.bottom()].map(|v| (v * self.scale).round());
        let part = |i: &Instance| {
            let [x, y, w, h] = i.rect;
            let c = [i.clip[0].max(l), i.clip[1].max(t), i.clip[2].min(r), i.clip[3].min(b)];
            let is_seen = x < c[2] && x + w > c[0] && y < c[3] && y + h > c[1] && c[0] < c[2] && c[1] < c[3];
            let clip = [c[0] - l, c[1] - t, c[2] - l, c[3] - t];
            let mut i = Instance { rect: [x - l, y - t, w, h], clip, ..*i };
            if i.shape[2] == crate::scene::kind::SEGMENT {
                i.uv = [i.uv[0] - l, i.uv[1] - t, i.uv[2] - l, i.uv[3] - t];
            }
            is_seen.then_some(i)
        };
        let mut instances: Vec<Instance> = self.scene.instances.iter().filter_map(part).collect();
        // A line around it, as what is below may have the same color.
        let (w, h, line) = (r - l, b - t, self.scale.round().max(1.0));
        let c = if self.title_color.brightness() < 0.5 { 1.0 } else { 0.0 };
        for rect in
            [[0.0, 0.0, w, line], [0.0, h - line, w, line], [0.0, 0.0, line, h], [w - line, 0.0, line, h]]
        {
            instances.push(Instance {
                rect,
                clip: [0.0, 0.0, w, h],
                uv: [0.0; 4],
                color: [c, c, c, 0.25],
                shape: [0.0; 4],
            });
        }
        Scene { background: self.title_color, instances }
    }

    /// Where the first tab starts.
    pub fn first_tab(&self) -> f32 {
        self.tab_rows.first().map_or(0.0, |r| r.strip.x)
    }

    /// How far a place is from the left end of a tab.
    fn grab_of(&self, view: ViewId, x: f32) -> Option<f32> {
        let g = self.tab_rows.iter().position(|r| r.tabs.iter().any(|t| t.0 == view))?;
        let row = &self.tab_rows[g];
        let i = row.tabs.iter().position(|t| t.0 == view)?;
        let left: f32 = row.tabs[..i].iter().map(|t| t.1 - row.overlap).sum();
        Some((x - row.strip.x + self.tab_scroll[g] - left).clamp(0.0, row.tabs[i].1))
    }

    /// Where a tab was drawn.
    pub fn tab_place(&self, view: ViewId) -> Option<Rect> {
        self.hits.iter().find(|h| matches!(h.1, Target::Tab(_, v) if v == view)).map(|h| h.0)
    }

    /// Where the first tab would be on the screen, as scrolled now.
    pub fn tabs_start(&self) -> f32 {
        self.first_tab() - self.tab_scroll.first().copied().unwrap_or(0.0)
    }

    /// Tabs start to slide from where they are now.
    fn remember_tabs(&mut self) {
        for row in &self.tab_rows {
            let mut x = 0.0;
            for (v, w) in &row.tabs {
                self.tab_slides.entry(*v).or_insert(x);
                x += w - row.overlap;
            }
        }
    }

    /// Scrolls the tabs while one is held at their end.
    fn scroll_tabs(&mut self, app: &mut App, d: DraggedTab) -> bool {
        let Some((at, g)) = self.mouse.and_then(|m| Some((m, self.tab_row_near(m)?))) else { return false };
        let row = &self.tab_rows[g];
        let width = row.tabs.iter().find(|t| t.0 == d.view).map_or(0.0, |t| t.1);
        let all = row.tabs.iter().map(|t| t.1 - row.overlap).sum::<f32>() + row.overlap;
        let x = at.0 - d.grab.0;
        let step = match () {
            _ if x < row.strip.x => -8.0,
            _ if x + width > row.strip.right() => 8.0,
            _ => return false,
        };
        let Some(scroll) = self.tab_scroll.get_mut(g) else { return false };
        let to = (*scroll + step).min(all - row.strip.w).max(0.0);
        if to == *scroll {
            return false;
        }
        *scroll = to;
        self.mouse_move(app, at);
        true
    }

    /// Scrolls while the mouse is held above or below the text.
    fn auto_scroll(&mut self, app: &mut App, v: ViewId, at: (f32, f32), r: Rect) {
        let over = if at.1 < r.y { at.1 - r.y } else { (at.1 - r.bottom()).max(0.0) };
        let side = if at.0 < r.x { at.0 - r.x } else { (at.0 - r.x - app.view(v).size.0).max(0.0) };
        if over != 0.0 || side > 0.0 || (side < 0.0 && app.view(v).scroll.0 > 0.0) {
            app.view_mut(v).scroll_by(side * 0.2, f64::from(over) * 0.4);
        }
    }

    /// Keeps scrolling when the mouse is held still outside of the text.
    pub fn tick(&mut self, app: &mut App) -> bool {
        if let Some(d) = self.dragged_tab().filter(|d| d.moved) {
            return self.scroll_tabs(app, d);
        }
        let selecting =
            matches!(self.drag, Some(Drag::Select { .. } | Drag::Lines { .. } | Drag::Columns { .. }));
        let Some(at) = self.mouse.filter(|_| selecting) else { return false };
        let inside = self.hits.iter().any(|h| matches!(h.1, Target::Text(_)) && h.0.contains(at));
        if !inside {
            self.mouse_move(app, at);
        }
        !inside
    }

    fn is_text(&self, view: ViewId, at: (f32, f32)) -> bool {
        self.target(at).is_some_and(|t| t.1 == Target::Text(view))
    }

    /// Lets go of text or a tab that is dragged. Returns whether there was some.
    pub fn cancel_drag(&mut self, app: &mut App) -> bool {
        if let Some(Drag::Tab(d)) = self.drag {
            self.drag = None;
            if let Some((g, i)) = self.tab_from.filter(|_| d.moved && app.views.contains_key(&d.view)) {
                self.remember_tabs();
                app.move_tab(d.view, self.window, g, i);
            }
            return true;
        }
        let Some(Drag::Text { view, .. }) = self.drag else { return false };
        self.drag = None;
        if app.views.contains_key(&view) {
            app.view_mut(view).regions.remove("drop_target");
        }
        app.redraw = true;
        true
    }

    pub fn mouse_up(&mut self, app: &mut App, at: (f32, f32), copy: bool) {
        self.mouse = Some(at);
        app.redraw = true;
        self.last_click = Some((Instant::now(), at.0, at.1));
        let (target, pressed) = (self.target(at).map(|t| t.1), self.pressed.take());
        if self.takes_keys() && self.drag.is_none() {
            self.held = None;
            return self.release_float(app, target, pressed);
        }
        if let (Some(Target::Control(c)), true) = (&target, target == pressed)
            && *c != Control::Menu
            && button_is_left(self.held)
        {
            self.use_control(app, *c);
        }
        if let Some(Drag::Text { view, moved }) = self.drag.take()
            && app.views.contains_key(&view)
        {
            app.view_mut(view).regions.remove("drop_target");
            let to = self.text_at(app, view, at);
            if moved && self.is_text(view, at) {
                self.move_text(app, view, to, copy)
            } else if !moved {
                app.select(view, vec![Region::caret(to)])
            }
        }
        if let Some((v, name, args)) = self.on_release.take().filter(|r| app.views.contains_key(&r.0)) {
            self.run_with_event(app, v, at, &name, args);
        }
        self.held = None;
    }

    /// Runs what a package wants for the wheel, if any does.
    fn scroll_mapped(&mut self, app: &mut App, v: ViewId, at: (f32, f32), delta: f32, held: u8) -> bool {
        let Some(b) = app.mouse_binding(if delta > 0.0 { "scroll_up" } else { "scroll_down" }, held, 1)
        else {
            self.wheel = 0.0;
            return false;
        };
        self.wheel += delta;
        if self.wheel.abs() >= WHEEL_STEP {
            self.wheel = 0.0;
            if let Some((name, args)) = b.press.or(b.release) {
                self.run_with_event(app, v, at, &name, args);
            }
        }
        true
    }

    /// Puts the selected text somewhere else.
    fn move_text(&self, app: &mut App, v: ViewId, to: usize, copy: bool) {
        let selection = app.view(v).selection.clone();
        if selection.iter().any(|r| r.contains(to)) || app.buffer(v).read_only {
            return;
        }
        let text = remex_editor::cmd_text::selected_text(app, v, "\n");
        let mut changes: Vec<(std::ops::Range<usize>, Vec<u8>)> = vec![(to..to, text.clone().into_bytes())];
        if !copy {
            changes.extend(selection.iter().filter(|r| !r.is_empty()).map(|r| (r.range(), vec![])));
        }
        changes.sort_by_key(|c| c.0.start);
        app.buffer_mut(v).begin("drag_text", &Value::Null, &selection);
        if app.edit(v, &changes).is_empty() {
            return app.buffer_mut(v).end(&selection);
        }
        let removed: usize =
            changes.iter().filter(|c| c.0.end <= to && c.1.is_empty()).map(|c| c.0.len()).sum();
        let start = to - removed;
        app.select(v, vec![Region::new(start, start + text.len())]);
        let after = app.view(v).selection.clone();
        app.buffer_mut(v).end(&after);
    }

    pub fn mouse_leave(&mut self, app: &mut App) {
        if self.drag.is_none() {
            self.mouse = None;
            app.redraw = true;
        }
    }

    /// Scrolls whatever is at the mouse.
    pub fn scroll(&mut self, app: &mut App, at: (f32, f32), dx: f32, dy: f32, held: u8) {
        (self.mouse, self.shifted) = (Some(at), Some(Instant::now()));
        app.redraw = true;
        if self.takes_keys() {
            return self.scroll_menu(at, dy);
        }
        let in_list = |t: &Target| {
            matches!(
                t,
                Target::OverlayRow(_)
                    | Target::OverlayScroll
                    | Target::CompletionRow(_)
                    | Target::CompletionScroll
            )
        };
        let target = self.target(at).map(|t| t.1);
        if let Some(Target::Text(v)) = target
            // The shift key makes the wheel scroll to the side.
            && self.scroll_mapped(app, v, at, if dy == 0.0 { dx } else { dy }, held)
        {
            return;
        }
        let speed = app.prefs.global().float("scroll_speed", 1.0).max(0.1) as f32;
        let (dx, dy) = (dx * speed, dy * speed);
        match target {
            Some(
                Target::Text(v)
                | Target::Page(v)
                | Target::Gutter(v)
                | Target::Minimap(v)
                | Target::ScrollV(v)
                | Target::ScrollH(v)
                | Target::Fold(v, _),
            ) => {
                if app.completions.is_visible(v) && dy != 0.0 {
                    app.completions.hide();
                }
                app.hide_popup();
                app.view_mut(v).scroll_by(-dx, f64::from(-dy));
            }
            Some(Target::SideBar | Target::SideRow(..) | Target::SideScroll | Target::SideEdge) => {
                if let Some(w) = app.window_mut(self.window) {
                    w.side_bar.scroll = (w.side_bar.scroll - f64::from(dy)).max(0.0);
                }
            }
            Some(Target::Tabs(_) | Target::Tab(..) | Target::TabClose(_)) => {
                let row = self.tab_rows.iter().position(|r| r.bar.contains(at));
                if let Some(s) = row.and_then(|g| self.tab_scroll.get_mut(g)) {
                    *s = (*s - dx - dy).max(0.0);
                }
            }
            Some(t) if in_list(&t) => {
                let rows = self.overlay_rows;
                if matches!(t, Target::OverlayRow(_) | Target::OverlayScroll) {
                    if let Some(o) = app.window_mut(self.window).and_then(|w| w.overlay.as_mut()) {
                        let max = o.rows.len().saturating_sub(rows) as f32;
                        o.scroll = (o.scroll - dy / 26.0).clamp(0.0, max);
                    }
                } else {
                    let max = app.completions.shown.len() as isize;
                    let to = self.completion_scroll as isize - (dy / 18.0).round() as isize;
                    self.completion_scroll = to.clamp(0, max) as usize;
                }
            }
            _ => {}
        }
    }

    /// Where input methods should show their window, in the window.
    pub fn caret_rect(&self, app: &App) -> Option<Rect> {
        let v = app.window(self.window)?.focused_view()?;
        self.position_rect(app, v, app.view(v).selection.last().b)
    }

    /// Where a position of a view is in the window.
    pub(crate) fn position_rect(&self, app: &App, v: ViewId, at: usize) -> Option<Rect> {
        let view = app.view(v);
        let r = self.text_rect(app, v);
        let (row, x) = view.locate(&app.buffer(v).rope, at);
        let h = view.line_height();
        let y = (view.row_top(row) - view.shown_y) as f32;
        Some(Rect::new(r.x + x - view.scroll.0, r.y + y, 1.0, h))
    }

    /// Paths a drop at a place is meant for: `true` adds folders.
    pub fn is_side_bar(&self, at: (f32, f32)) -> bool {
        matches!(self.target(at), Some((_, Target::SideBar | Target::SideRow(..))))
    }
}

/// What is left of `r` without `hole`.
fn cut(r: &Region, hole: &Region) -> Vec<Region> {
    let (a, b) = (r.begin(), r.end());
    let (x, y) = (hole.begin(), hole.end());
    if y <= a || x >= b {
        return vec![*r];
    }
    let mut out = Vec::new();
    if x > a {
        out.push(Region::new(a, x));
    }
    if y < b {
        out.push(Region::new(y, b));
    }
    out
}

/// Arguments of a command as a value.
pub(crate) fn args(list: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in list {
        m.insert(*k, v.clone());
    }
    Value::Object(m)
}

/// Is there selected text at a position?
fn is_selected(app: &App, v: ViewId, at: usize) -> bool {
    app.view(v).selection.iter().any(|r| !r.is_empty() && r.begin() <= at && at < r.end())
}
