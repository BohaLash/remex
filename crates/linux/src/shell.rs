//! Connects the editor with the desktop: the main loop, windows and what the
//! editor asks the system to do.

use crate::bus::{Bus, Choice, Look, News, font_name};
use crate::display::{Board, Display, Dragged, Edge, Event, Placement, Point, Shape, Wanted};
use crate::fonts::{Fonts, ViewFont};
use crate::tabs::TabDrag;
use crate::watch::{Folders, Watcher};
use crate::{desktop, spelling, trash};
use remex_config::{Map, Settings, Value, json, map};
use remex_editor::app::{FileDialog, FontDone, PathsDone};
use remex_editor::context::{KeyPress, KeyResult};
use remex_editor::keymap::mods;
use remex_editor::layout::Measure;
use remex_editor::prefs::Prefs;
use remex_editor::preload::Preloaded;
use remex_editor::spell::Checked;
use remex_editor::window::{Focus, Window};
use remex_editor::{App, Effect, Platform, Region, ViewId, WindowId, quick};
use remex_raster::Raster;
use remex_ui::controls::{Control, Controls};
use remex_ui::scene::FontSpec;
use remex_ui::{Backend, Button, Cursor, Rect, Ui};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// How to start.
pub struct Options {
    /// Where to keep what is only true for this computer.
    pub local: PathBuf,
    /// Comes from [`remex_editor::preload::start`].
    pub preloaded: Receiver<Preloaded>,
    /// Opens files.
    pub open: Box<dyn FnOnce(&mut App) + Send>,
    /// Adds plugins, once the first window is there.
    pub plugins: Box<dyn FnOnce(&mut App)>,
}

pub(crate) struct Win {
    pub id: WindowId,
    pub ui: Ui,
    pub placement: Placement,
    /// The display server knows the size, so that it can be drawn.
    placed: bool,
    seen: bool,
    dirty: bool,
    /// A frame was shown and the next one has to wait.
    waiting: bool,
    /// When to draw again if nothing happens before.
    due: Option<Instant>,
    /// State of the atlas that the scene was made for.
    generation: u64,
    title: String,
    /// When the place on the screen changed, and what it was before that.
    changed: Instant,
    before: Option<[f64; 4]>,
    /// The last press, to count clicks.
    click: (Instant, Point, Button, usize),
    /// The title bar was pressed here, and moves the window once the mouse
    /// moves.
    title_press: Option<Point>,
    /// The icon of a file was pressed.
    file_press: Option<(PathBuf, Point)>,
    /// What was selected when other applications were told last.
    told: Option<(ViewId, u64)>,
}

/// After this time without a change memory is given back.
const PAUSE: Duration = Duration::from_secs(2);
/// Height of the title bar, which has the tabs in it.
const TITLE_BAR: f32 = 34.0;
/// Questions so soon after a command or click are the answer to it.
const ANSWERS: Duration = Duration::from_millis(1500);
/// Clicks that come so close are counted together.
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

pub(crate) type Screen = Rc<RefCell<Box<dyn Display>>>;

pub(crate) struct Shell {
    pub app: App,
    pub windows: Vec<Win>,
    pub fonts: Rc<Fonts>,
    pub display: Screen,
    pub raster: Raster,
    bus: Option<Bus>,
    known: Known,
    is_gnome: bool,
    local: PathBuf,
    watcher: Option<Watcher>,
    /// The last click or command, if nothing was typed since.
    acted: Option<Instant>,
    /// What to do with the files of dialogs that are open.
    dialogs: HashMap<u32, (WindowId, FileDialog, PathsDone)>,
    pub tab_drag: Option<TabDrag>,
    /// A file was handed to the desktop to be dragged.
    quitting: bool,
    /// A window that comes to the front once it is there, with leave of the
    /// desktop.
    to_front: Option<(WindowId, String)>,
    focus: Option<WindowId>,
    rest: Option<Instant>,
    wake: Arc<OwnedFd>,
    started: bool,
}

struct Linux {
    fonts: Rc<Fonts>,
    display: Screen,
    wake: Arc<OwnedFd>,
}

impl Platform for Linux {
    fn measure(&self, s: &Settings) -> Rc<dyn Measure> {
        Rc::new(ViewFont::new(self.fonts.clone(), s))
    }

    fn clipboard(&self) -> Option<String> {
        self.display.borrow_mut().text(Board::Clipboard).map(|t| t.replace("\r\n", "\n"))
    }

    fn set_clipboard(&self, text: &str) {
        self.display.borrow_mut().set_text(Board::Clipboard, text);
    }

    fn selected_elsewhere(&self) -> Option<String> {
        self.display.borrow_mut().text(Board::Selection)
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wake = self.wake.clone();
        Arc::new(move || crate::signal(wake.as_raw_fd()))
    }

    fn check_spelling(&self, texts: Vec<String>, language: Option<String>, done: Checked) {
        spelling::check(texts, language, done);
    }

    fn suggest_spelling(&self, word: &str, language: Option<String>) -> Vec<String> {
        spelling::suggest(word, language)
    }

    fn spelling_languages(&self) -> Vec<String> {
        spelling::languages()
    }
}

/// The program was asked to end.
static ENDED: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_end(_: i32) {
    ENDED.store(true, Relaxed);
    crate::signal(WAKE.load(Relaxed));
}

fn fatal(text: &str) -> ! {
    eprintln!("remex: {text}");
    desktop::show_error(text);
    std::process::exit(1)
}

/// What was found out when the program ran last, as doing so takes longer than
/// the first window should.
#[derive(Clone, Default, PartialEq)]
struct Known {
    look: Look,
    /// The fonts that a window needs.
    fonts: Vec<FontSpec>,
}

impl Known {
    const FILE: &str = "Desktop.json";

    fn read(local: &Path) -> Known {
        let text = std::fs::read_to_string(local.join(Known::FILE)).unwrap_or_default();
        let v = json::parse(&text).unwrap_or_default();
        let text = |k: &str| v.str(k).map(str::to_owned);
        let look =
            Look { dark: v.bool("dark"), font: text("font"), mono: text("mono"), buttons: text("buttons") };
        let font = |f: &Value| {
            let family = f.str("family")?.to_owned();
            let on = |k: &str| f.bool(k) == Some(true);
            Some(FontSpec {
                family,
                size: f.get("size")?.as_f64()? as f32,
                bold: on("bold"),
                italic: on("italic"),
            })
        };
        let fonts = v.get("fonts").map_or(&[][..], Value::items).iter().filter_map(font).take(16).collect();
        Known { look, fonts }
    }

    fn write(&self, local: &Path) {
        let mut m = Map::new();
        if let Some(d) = self.look.dark {
            m.insert("dark", d);
        }
        for (k, v) in [("font", &self.look.font), ("mono", &self.look.mono), ("buttons", &self.look.buttons)]
        {
            if let Some(v) = v {
                m.insert(k, v.as_str());
            }
        }
        let font = |f: &FontSpec| {
            Value::from(map! {
                "family" => f.family.as_str(), "size" => f64::from(f.size), "bold" => f.bold, "italic" => f.italic
            })
        };
        m.insert("fonts", self.fonts.iter().map(font).collect::<Vec<_>>());
        let _ = std::fs::create_dir_all(local);
        let _ = std::fs::write(local.join(Known::FILE), json::to_string(&Value::Object(m)));
    }
}

/// Goes from one thread to another as a whole.
struct Moved<T>(T);

// Safety: whoever makes one of these gives away everything that is shared with
// the value.
unsafe impl<T> Send for Moved<T> {}

/// Opens the fonts on another thread, as that takes as long as all the rest.
fn load_fonts(known: &Known) -> std::thread::JoinHandle<Result<Moved<Fonts>, String>> {
    let known = known.clone();
    std::thread::spawn(move || {
        let fonts = Fonts::new(system_fonts(&known.look))?;
        known.fonts.iter().for_each(|f| fonts.prepare(f));
        Ok(Moved(fonts))
    })
}

fn system_fonts(look: &Look) -> [Option<String>; 2] {
    [&look.font, &look.mono].map(|f| f.as_deref().map(|f| font_name(f).to_owned()))
}

/// Connects to the desktop.
fn connect() -> Option<Box<dyn Display>> {
    let has = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let wanted = std::env::var("REMEX_DISPLAY").unwrap_or_default();
    if wanted != "x11"
        && (has("WAYLAND_DISPLAY") || has("WAYLAND_SOCKET"))
        && let Some(d) = crate::wayland::Wayland::new()
    {
        return Some(Box::new(d));
    }
    if wanted != "wayland" && has("DISPLAY") { Some(Box::new(crate::x11::X11::new()?)) } else { None }
}

/// Runs the application until it quits.
pub fn run(o: Options) {
    let started = Instant::now();
    // Programs that are started from here are not part of our own start.
    let startup = desktop::take_startup();
    let wake = Arc::new(crate::new_event().unwrap_or_else(|| fatal("there are no free files")));
    WAKE.store(wake.as_raw_fd(), Relaxed);
    // Safety: the handler only does what is allowed there. The memory manager
    // keeps less for threads that hardly need any.
    unsafe {
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(s, on_end as *const () as libc::sighandler_t);
        }
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        #[cfg(target_env = "gnu")]
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    let known = Known::read(&o.local);
    let fonts = load_fonts(&known);
    let Some(display) = connect() else {
        fatal("there is no display. Remex needs a desktop with Wayland or X11")
    };
    let mut preloaded = o.preloaded.recv().expect("the thread that loads packages works");
    let session = preloaded.session.take();
    let mut prefs = Prefs::from_preloaded(preloaded);
    prefs.dark = known.look.dark.unwrap_or(false);
    let fonts = match fonts.join() {
        Ok(Ok(Moved(f))) => Rc::new(f),
        Ok(Err(e)) => fatal(&e),
        Err(_) => fatal("the fonts cannot be opened"),
    };
    let display: Screen = Rc::new(RefCell::new(display));
    let platform = Linux { fonts: fonts.clone(), display: display.clone(), wake: wake.clone() };
    let mut app = App::new(prefs, Box::new(platform));
    app.quits_with_last_window = true;
    let restored = session.is_some_and(|s| app.restore(&s));
    if !restored || app.windows.is_empty() {
        app.new_window();
    }
    (o.open)(&mut app);
    app.activation = app.activation.take().or(startup);
    let mut shell = Shell {
        app,
        windows: vec![],
        fonts,
        display,
        raster: Raster::default(),
        bus: None,
        known,
        is_gnome: std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|n| n == "GNOME")),
        local: o.local,
        watcher: None,
        acted: None,
        dialogs: HashMap::new(),
        tab_drag: None,
        quitting: false,
        to_front: None,
        focus: None,
        rest: None,
        wake,
        started: false,
    };
    let mut plugins = Some(o.plugins);
    while !shell.quitting {
        shell.pump();
        let next = shell.frames();
        if !shell.started && shell.windows.iter().any(|w| w.waiting) {
            shell.started = true;
            if std::env::var_os("REMEX_TIME").is_some() {
                eprintln!("window after {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
            }
        } else if shell.started
            && let Some(plugins) = plugins.take()
        {
            // All that is not needed to see the first window.
            shell.bus = Bus::new();
            plugins(&mut shell.app);
            shell.app.load_metadata();
            shell.watch();
            shell.remember();
            continue;
        }
        if !shell.quitting {
            shell.wait(next);
        }
    }
    shell.display.borrow_mut().finish();
    // Nothing has to be cleaned up that the system does not clean faster.
    std::process::exit(0);
}

impl Shell {
    /// Keeps what helps to start faster.
    fn remember(&mut self) {
        let known = Known { look: self.known.look.clone(), fonts: self.fonts.in_use(16) };
        if known != self.known {
            known.write(&self.local);
            self.known = known;
        }
    }

    pub fn window(&mut self, id: WindowId) -> Option<&mut Win> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    /// Runs what is due and what the editor asks for.
    fn pump(&mut self) {
        for _ in 0..20 {
            self.app.run_tasks();
            let effects = std::mem::take(&mut self.app.effects);
            if effects.is_empty() {
                break;
            }
            effects.into_iter().for_each(|e| self.effect(e));
        }
    }

    /// Sleeps until something happens, and handles it.
    fn wait(&mut self, next: Option<Instant>) {
        let mut display = self.display.borrow_mut();
        display.flush();
        let next = next.into_iter().chain(display.due()).chain(self.rest).min();
        let entry = |fd: RawFd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let bus = self.bus.as_ref().map_or(-1, Bus::fd);
        let mut fds = [entry(display.fd()), entry(self.wake.as_raw_fd()), entry(bus)];
        let wait = next.map(|n| n.saturating_duration_since(Instant::now()));
        let time = wait.map(|w| libc::timespec { tv_sec: w.as_secs() as _, tv_nsec: w.subsec_nanos() as _ });
        let time = time.as_ref().map_or(std::ptr::null(), |t| t as *const _);
        // Safety: there are three entries, of which the last may be unused.
        unsafe { libc::ppoll(fds.as_mut_ptr(), 3, time, std::ptr::null()) };
        let events = display.events();
        drop(display);
        if fds[1].revents != 0 {
            crate::clear(self.wake.as_raw_fd());
            if ENDED.swap(false, Relaxed) {
                self.app.quit();
            }
        }
        events.into_iter().for_each(|e| self.event(e));
        if fds[2].revents != 0
            && let Some(b) = &mut self.bus
        {
            let open = b.read();
            let news = b.news();
            if !open {
                self.bus = None;
            }
            news.into_iter().for_each(|n| self.news(n));
        }
        if self.rest.take_if(|r| *r <= Instant::now()).is_some() {
            self.display.borrow_mut().rest();
            // Safety: this only gives back memory that is free.
            #[cfg(target_env = "gnu")]
            unsafe {
                libc::malloc_trim(0);
            }
        }
    }

    /// Draws what changed. Returns when there is something to do next.
    fn frames(&mut self) -> Option<Instant> {
        if std::mem::take(&mut self.app.redraw) {
            self.windows.iter_mut().for_each(|w| w.dirty = true);
        }
        let now = Instant::now();
        let mut next = self.app.next_timer();
        for i in 0..self.windows.len() {
            let w = &mut self.windows[i];
            if !w.placed || !w.seen || w.waiting {
                continue;
            }
            if !w.dirty && w.due.is_some_and(|d| d <= now) && !self.blink(i) {
                self.windows[i].dirty = true;
            }
            if self.windows[i].dirty {
                self.draw(i);
            }
            let w = &self.windows[i];
            if !w.waiting {
                next = next.into_iter().chain(w.due).min();
            }
        }
        next
    }

    /// The display is ready for another frame.
    fn tick(&mut self, id: WindowId) {
        let animated = self.app.views.values().any(|v| v.shown_y != v.scroll.1);
        let app = &mut self.app;
        if animated {
            app.redraw = true;
        }
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.waiting = false;
            w.dirty |= w.ui.tick(app);
        }
    }

    /// Lets the carets blink without a new scene. Returns whether that was
    /// enough.
    fn blink(&mut self, i: usize) -> bool {
        let w = &mut self.windows[i];
        // The scene points to glyphs that may have moved.
        if w.generation != self.fonts.generation() {
            return false;
        }
        let Some(next) = w.ui.blink(&self.app) else { return false };
        w.due = Some(Instant::now() + next);
        self.present(i);
        true
    }

    fn present(&mut self, i: usize) {
        let w = &mut self.windows[i];
        self.raster.upload(&self.fonts.atlas, w.generation);
        let focused = self.focus == Some(w.id);
        let mut display = self.display.borrow_mut();
        w.waiting = display.present(w.id, &mut self.raster, &w.ui.scene, focused);
        self.rest = Some(Instant::now() + PAUSE);
    }

    fn draw(&mut self, i: usize) {
        let controls = self.controls(&self.windows[i]);
        let (app, w) = (&mut self.app, &mut self.windows[i]);
        w.dirty = false;
        (w.ui.size, w.ui.scale, w.ui.key) = (w.placement.size, w.placement.scale, self.focus == Some(w.id));
        w.ui.set_controls(controls.0, controls.1);
        let next = w.ui.draw(app, &*self.fonts);
        w.due = next.map(|d| Instant::now() + d);
        w.generation = self.fonts.generation();
        self.present(i);
        let w = &mut self.windows[i];
        let title = self.app.window_title(w.id);
        let title = if title == "Remex" { title } else { title + " - Remex" };
        // Others may stumble over them.
        let title: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let mut display = self.display.borrow_mut();
        if w.title != title {
            display.set_title(w.id, &title);
            w.title = title;
        }
        if self.focus == Some(w.id) {
            let caret = if w.ui.takes_keys() { None } else { w.ui.caret_rect(&self.app) };
            display.set_caret(w.id, caret);
        }
    }

    /// The height of the title bar and its buttons.
    fn controls(&self, w: &Win) -> (f32, Controls) {
        if self.app.window(w.id).is_some_and(|w| w.distraction_free) {
            return (0.0, Controls::default());
        }
        let mut c = Controls { maximized: w.placement.maximized, ..Controls::default() };
        c.left.push(Control::Menu);
        if !w.placement.system_bar && !w.placement.full_screen {
            let side = |list: &str| -> Vec<Control> {
                let one = |n: &str| match n.trim() {
                    "minimize" if !w.placement.no_minimize => Some(Control::Minimize),
                    "maximize" if !w.placement.no_maximize => Some(Control::Maximize),
                    "close" => Some(Control::Close),
                    _ => None,
                };
                list.split(',').filter_map(one).collect()
            };
            // Others may only have the setting because something of GNOME is there.
            let layout = self.known.look.buttons.as_deref().filter(|_| self.is_gnome);
            let layout = layout.unwrap_or(":minimize,maximize,close");
            let (left, right) = layout.split_once(':').unwrap_or((layout, ""));
            c.left.splice(0..0, side(left));
            c.right = side(right);
        }
        (TITLE_BAR, c)
    }

    /// Watches the folders that matter now.
    fn watch(&mut self) {
        let all = self.app.watched();
        let paths = &self.app.prefs.paths;
        let folders = self.app.windows.iter().flat_map(|w| &w.side_bar.folders).map(|f| f.path.clone());
        let deep = folders.chain([paths.packages(), paths.installed()]).collect();
        let flat = all.difference(&deep).cloned().collect();
        let handle = self.app.handle();
        self.watcher
            .get_or_insert_with(|| {
                // What is not there would be noticed late.
                drop(std::fs::create_dir_all(self.app.prefs.paths.user()));
                Watcher::new(Box::new(move |p| handle.post(move |app| app.files_changed(&p))))
            })
            .watch(Folders { deep, flat });
    }

    // Events

    fn event(&mut self, e: Event) {
        match e {
            Event::Placed(id, p) => {
                let Some(w) = self.window(id) else { return };
                if w.placement.full_screen != p.full_screen
                    && let Some(w) = self.app.window_mut(id)
                {
                    w.full_screen = p.full_screen;
                }
                let Some(w) = self.window(id) else { return };
                (w.placement, w.placed, w.dirty) = (p, true, true);
                // A new size is answered at once, so that the edge follows the
                // mouse.
                w.waiting = false;
                self.save_frame(id, None);
                if let Some((_, token)) = self.to_front.take_if(|t| t.0 == id) {
                    self.display.borrow_mut().activate(id, Some(&token));
                }
            }
            Event::At(id, at) => self.save_frame(id, Some(at)),
            Event::Frame(id) => self.tick(id),
            Event::Lost(id) => self.window(id).into_iter().for_each(|w| w.dirty = true),
            Event::Seen(id, seen) => {
                if let Some(w) = self.window(id) {
                    (w.seen, w.waiting) = (seen, false);
                    w.dirty |= seen;
                }
            }
            // One question about what is not saved is enough.
            Event::Close(id) if self.window(id).is_some_and(|w| w.ui.has_question()) => {}
            Event::Close(id) => {
                self.acted = Some(Instant::now());
                // Questions are shown in this window.
                self.app.active_window = Some(id);
                self.app.run_in(Some(id), None, "close_window", &Value::Null);
            }
            Event::Focus(id, on) => self.focused(id, on),
            Event::Moved(id, at, held) => self.moved(id, at, held),
            Event::Left(id) => {
                let app = &mut self.app;
                if let Some(w) = self.windows.iter_mut().find(|w| w.id == id && !w.ui.is_held()) {
                    w.ui.mouse_leave(app);
                }
            }
            Event::Pressed(id, at, button, held, _) => self.pressed(id, at, button, held),
            Event::Released(id, at, button, held) => self.released(id, at, button, held),
            Event::Scrolled(id, at, by, held) => {
                let app = &mut self.app;
                if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                    w.ui.scroll(app, at, by.0, by.1, held);
                }
            }
            Event::Key(id, p) => self.key(id, &p),
            Event::ControlUp(id) => self.app.control_released(id),
            Event::Composed(id, text, range) => {
                if let Some(v) = self.app.window(id).and_then(|w| w.focused_view()) {
                    self.app.compose(v, &text, range);
                }
            }
            Event::Committed(id, text) => {
                let Some(v) = self.app.window(id).and_then(|w| w.focused_view()) else { return };
                if self.app.composing(v).is_some() {
                    self.app.compose(v, "", 0..0);
                }
                self.app.type_text(id, &text);
            }
            Event::Dropped(id, at, files, text) => self.dropped(id, at, &files, text),
            Event::DraggedOver(over) => self.tab_over(over),
            Event::DragEnded(over, screen) => self.tab_dropped(over, screen),
            Event::Gone => {
                // The windows are gone, but not what was written in them.
                let _ = if self.app.keeps_session { self.app.save_session() } else { Ok(()) };
                self.quitting = true;
            }
        }
    }

    fn focused(&mut self, id: WindowId, on: bool) {
        self.focus = if on { Some(id) } else { self.focus.filter(|f| *f != id) };
        let app = &mut self.app;
        if !on && let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.ui.close_menu(app);
        }
        app.window_focused(id, on);
        app.redraw = true;
        if on {
            // Files may have changed where nobody watches.
            for v in app.views.keys().copied().collect::<Vec<_>>() {
                if app.views.contains_key(&v) {
                    app.check_file(v);
                }
            }
        }
    }

    fn save_frame(&mut self, id: WindowId, at: Option<(f64, f64)>) {
        let Some(w) = self.window(id) else { return };
        let p = w.placement;
        if !w.placed {
            return;
        }
        let fills = p.maximized || p.full_screen;
        // Windows get the size of the screen before it is known what for.
        let is_new = w.changed.elapsed() > Duration::from_millis(500);
        let before = w.before;
        if !fills {
            w.changed = Instant::now();
        }
        let Some(of_app) = self.app.window_mut(id) else { return };
        of_app.maximized = p.maximized;
        if fills {
            if !is_new {
                of_app.frame = before;
            }
            return;
        }
        let old = of_app.frame;
        if is_new && let Some(w) = self.window(id) {
            w.before = old;
        }
        let Some(w) = self.app.window_mut(id) else { return };
        let old = w.frame.map_or((f64::NAN, f64::NAN), |f| (f[0], f[1]));
        let (x, y) = at.unwrap_or(old);
        // Where windows do not know their place it stays unknown.
        let known = |v: f64| if v.is_nan() { -1e6 } else { v };
        w.frame = Some([known(x), known(y), p.size.0 as f64, p.size.1 as f64]);
    }

    /// The edge of the window at a place, if it can be dragged.
    fn edge_at(p: &Placement, (x, y): Point) -> Option<Edge> {
        let ([left, top, right, bottom], (w, h)) = (p.edges(), p.size);
        let inside = if p.shadow && p.is_free() { 3.0 } else { 5.0 };
        // The scroll bar needs the most of its place.
        let (l, r) = (left && x < inside, right && x >= w - inside.min(3.0));
        let (t, b) = (top && y < inside, bottom && y >= h - inside);
        if !(l || r || t || b) {
            return None;
        }
        const CORNER: f32 = 16.0;
        let (near_l, near_r) = (left && x < CORNER, right && x >= w - CORNER);
        let (near_t, near_b) = (top && y < CORNER, bottom && y >= h - CORNER);
        Some(match () {
            _ if near_t && near_l => Edge::TopLeft,
            _ if near_t && near_r => Edge::TopRight,
            _ if near_b && near_l => Edge::BottomLeft,
            _ if near_b && near_r => Edge::BottomRight,
            _ if t => Edge::Top,
            _ if b => Edge::Bottom,
            _ if l => Edge::Left,
            _ => Edge::Right,
        })
    }

    fn show_cursor(&mut self, id: WindowId, at: Point) {
        let Some(w) = self.window(id) else { return };
        let edge = if w.ui.is_held() { None } else { Self::edge_at(&w.placement, at) };
        let shape = match (edge, w.ui.cursor()) {
            (Some(e), _) => Shape::Edge(e),
            (_, Cursor::Arrow) => Shape::Arrow,
            (_, Cursor::Text) => Shape::Text,
            (_, Cursor::Hand) => Shape::Hand,
            (_, Cursor::ResizeH) => Shape::ResizeH,
            (_, Cursor::ResizeV) => Shape::ResizeV,
        };
        self.display.borrow_mut().set_cursor(shape);
    }

    fn moved(&mut self, id: WindowId, at: Point, _held: u8) {
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        let away = |from: Point, by: f32| (at.0 - from.0).hypot(at.1 - from.1) >= by;
        if let Some(from) = w.title_press {
            if away(from, 4.0) {
                w.title_press = None;
                w.ui.mouse_up(app, from, false);
                self.display.borrow_mut().start_move(id);
            }
            return;
        }
        if let Some((file, from)) = &w.file_press {
            if away(*from, 4.0) {
                let (file, from) = (file.clone(), *from);
                w.file_press = None;
                w.ui.mouse_up(app, from, false);
                let icon = w.ui.picture_of(Rect::new(from.0 - 14.0, from.1 - 12.0, 28.0, 24.0));
                let mut display = self.display.borrow_mut();
                display.start_drag(id, Dragged::File(file), &mut self.raster, &icon, (28.0, 24.0));
                w.ui.mouse_leave(app);
            }
            return;
        }
        if !w.ui.is_held() && Self::edge_at(&w.placement, at).is_some() {
            w.ui.mouse_leave(app);
        } else {
            w.ui.mouse_move(app, at);
            if w.ui.is_tab_out(at) {
                return self.tear_off(id);
            }
        }
        self.show_cursor(id, at);
    }

    fn pressed(&mut self, id: WindowId, at: Point, button: Button, held: u8) {
        self.acted = Some(Instant::now());
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        if app.window(id).and_then(|w| w.focused_view()).is_some_and(|v| app.composing(v).is_some()) {
            // A click elsewhere ends what an input method began.
            if let Some(v) = app.window(id).and_then(|w| w.focused_view()) {
                app.end_composing(v);
            }
            self.display.borrow_mut().reset_input(id);
        }
        if button == Button::Left
            && !w.ui.takes_keys()
            && let Some(edge) = Self::edge_at(&w.placement, at)
        {
            return self.display.borrow_mut().start_resize(id, edge);
        }
        let (now, last) = (Instant::now(), w.click);
        let near = (at.0 - last.1.0).hypot(at.1 - last.1.1) < 5.0;
        let again = button == last.2 && near && now - last.0 < DOUBLE_CLICK;
        let clicks = if again { last.3 + 1 } else { 1 };
        w.click = (now, at, button, clicks);

        let file = w.ui.file_at(at).filter(|_| button == Button::Left && !w.ui.takes_keys());
        w.file_press = file.map(|f| (f, at));
        let title = w.ui.is_title_bar(at) && !w.ui.takes_keys();
        if title && button == Button::Right {
            return self.display.borrow_mut().show_window_menu(id, at);
        }
        if title && button == Button::Left && clicks == 2 && !w.placement.full_screen {
            let on = !w.placement.maximized;
            return self.display.borrow_mut().set_maximized(id, on);
        }
        w.ui.mouse_down(app, at, button, clicks, held);
        if title && button == Button::Left && clicks == 1 && held & mods::CTRL == 0 {
            w.title_press = Some(at);
        }
        self.show_cursor(id, at);
    }

    fn released(&mut self, id: WindowId, at: Point, _button: Button, held: u8) {
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        (w.title_press, w.file_press) = (None, None);
        w.ui.mouse_up(app, at, held & mods::CTRL != 0);
        self.tell_selection(id);
        self.show_cursor(id, at);
    }

    fn key(&mut self, id: WindowId, p: &KeyPress) {
        if p.key.name == "escape" && self.tab_drag.is_some() {
            return self.cancel_tab();
        }
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        w.ui.by_mouse = false;
        if p.key.name == "escape" && w.ui.cancel_drag(app) {
            return;
        }
        // Typing leads to no questions, but commands do.
        let is_command = |w: &Window| {
            let is_f = p.key.name.len() > 1 && p.key.name.starts_with('f');
            let held = p.key.mods & (mods::CTRL | mods::SUPER | mods::ALT) != 0;
            held || is_f || w.overlay.is_some() || w.focus != Focus::Tabs
        };
        let is_command = w.ui.takes_keys() || app.window(id).is_some_and(is_command);
        self.acted = is_command.then(Instant::now);
        if w.ui.takes_keys() && w.ui.key(app, p) {
            return;
        }
        if app.key_press(id, p) == KeyResult::Unhandled {
            let alone = p.key.mods == mods::ALT;
            let letter = p.key.name.chars().next().filter(|_| alone && p.key.name.chars().count() == 1);
            if p.key.name == "f10" && p.key.mods == 0 {
                w.ui.open_main_menu(app, None);
            } else if letter.is_some_and(|c| w.ui.open_main_menu(app, Some(c))) {
            } else if !p.text.is_empty() && p.key.mods & (mods::CTRL | mods::SUPER | mods::ALT) == 0 {
                app.type_text(id, &p.text);
            }
        }
        if p.key.mods & (mods::CTRL | mods::SUPER) == 0 && !p.text.is_empty() {
            self.display.borrow_mut().set_cursor(Shape::None);
        }
        self.tell_selection(id);
    }

    /// Lets the middle button of the mouse paste what is selected.
    fn tell_selection(&mut self, id: WindowId) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let Some(v) = self.app.window(id).and_then(|w| w.focused_view()) else { return };
        let regions = &self.app.view(v).selection;
        // It would be copied with every key otherwise.
        const MOST: usize = 4 << 20;
        let len: usize = regions.iter().map(|r| r.end() - r.begin()).sum();
        let mut hash = DefaultHasher::new();
        regions.iter().for_each(|r| (r.a, r.b).hash(&mut hash));
        self.app.buffer(v).change_count.hash(&mut hash);
        let new = Some((v, hash.finish()));
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        // What a field or another tab had selected before is nothing new.
        let is_other = w.told.is_some_and(|t| t.0 != v);
        if len > MOST || w.told == new {
            return;
        }
        w.told = new;
        if is_other || len == 0 {
            return;
        }
        if let Some(text) = self.app.shared_selection(id) {
            self.display.borrow_mut().set_text(Board::Selection, &text);
        }
    }

    fn dropped(&mut self, id: WindowId, at: Point, files: &[PathBuf], text: Option<String>) {
        if self.focus != Some(id) {
            self.display.borrow_mut().activate(id, None);
        }
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        if !files.is_empty() {
            return app.open_paths(id, files, w.ui.is_side_bar(at));
        }
        if let Some(text) = text {
            // It goes to where it was let go.
            w.ui.mouse_down(app, at, Button::Left, 1, 0);
            w.ui.mouse_up(app, at, false);
            let args = map! { "text" => text }.into();
            app.run_in(Some(id), None, "paste_text", &args);
        }
    }

    // What the desktop tells

    fn news(&mut self, n: News) {
        match n {
            News::Look(look) => {
                if look == self.known.look {
                    return;
                }
                let old = std::mem::replace(&mut self.known.look, look);
                self.known.write(&self.local);
                if old.dark != self.known.look.dark {
                    self.app.prefs.dark = self.known.look.dark.unwrap_or(false);
                    self.app.reload_settings();
                }
                if self.fonts.set_system(system_fonts(&self.known.look)) {
                    self.app.fonts_changed();
                }
                self.app.redraw = true;
            }
            News::Files(id, files) => {
                let Some((window, dialog, done)) = self.dialogs.remove(&id) else { return };
                match files {
                    Some(files) => done(&mut self.app, files),
                    None => self.other_dialog(window, dialog, done),
                }
            }
        }
    }

    // Effects

    fn effect(&mut self, e: Effect) {
        match e {
            Effect::OpenWindow(id) => self.open_window(id),
            Effect::CloseWindow(id) => {
                if let Some(n) = self.windows.iter().position(|w| w.id == id) {
                    self.windows.remove(n).ui.cancel_questions(&mut self.app);
                }
                self.focus.take_if(|f| *f == id);
                self.display.borrow_mut().close(id);
                if self.app.windows.is_empty() {
                    self.quitting = true;
                }
            }
            Effect::BringToFront(id) => {
                let token = self.app.activation.take();
                match self.windows.iter().find(|w| w.id == id).map(|w| w.placed) {
                    Some(true) => self.display.borrow_mut().activate(id, token.as_deref()),
                    Some(false) => self.to_front = token.map(|t| (id, t)),
                    None => {}
                }
            }
            Effect::Dialog(id, dialog, done) => self.dialog(id, dialog, done),
            Effect::Ask(text, buttons, done) => {
                let app = &mut self.app;
                let id = app.active_window.or(self.focus);
                let w =
                    self.windows.iter().position(|w| Some(w.id) == id).or(self.windows.len().checked_sub(1));
                match w {
                    Some(i) => {
                        let sudden = self.acted.is_none_or(|t| t.elapsed() > ANSWERS);
                        self.windows[i].ui.ask(app, &text, buttons, sudden, done);
                        let id = self.windows[i].id;
                        if self.focus != Some(id) {
                            self.display.borrow_mut().activate(id, None);
                        }
                    }
                    None => done(app, buttons.len() - 1),
                }
                app.redraw = true;
            }
            Effect::ChooseFont(name, size, done) => self.choose_font(&name, size, done),
            Effect::OpenUrl(url) => desktop::open(&url, self.token()),
            Effect::Reveal(p) => {
                let token = self.token();
                let folder = if p.is_dir() { &p } else { p.parent().unwrap_or(&p) }.to_owned();
                let otherwise = move || desktop::open(&folder.to_string_lossy(), None);
                match &mut self.bus {
                    Some(b) => b.reveal(&p, token, otherwise),
                    None => otherwise(),
                }
            }
            Effect::Trash(p) => {
                if let Err(e) = trash::put_away(&p) {
                    let text = format!("{} could not be moved to the trash.\n\n{e}", p.display());
                    self.app.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| ())));
                }
                self.app.files_changed(&[p]);
                self.app.redraw = true;
            }
            Effect::ContextMenu(id, name) => {
                let app = &mut self.app;
                if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                    w.ui.open_context_menu(app, &name);
                }
            }
            Effect::FullScreen(id) => {
                if let Some(on) = self.window(id).map(|w| !w.placement.full_screen) {
                    self.display.borrow_mut().set_full_screen(id, on);
                }
            }
            Effect::Minimize(id) => self.display.borrow_mut().minimize(id),
            Effect::Maximize(id) => {
                if let Some(on) = self.window(id).map(|w| !w.placement.maximized) {
                    self.display.borrow_mut().set_maximized(id, on);
                }
            }
            Effect::MenuChanged => {
                if self.watcher.is_some() {
                    self.watch();
                }
            }
            Effect::ThemeChanged => self.app.redraw = true,
            Effect::Quit => self.quitting = true,
        }
    }

    /// Lets another program come to the front.
    fn token(&mut self) -> Option<String> {
        let id = self.focus?;
        self.display.borrow_mut().activation_token(id)
    }

    pub fn open_window(&mut self, id: WindowId) {
        let Some(w) = self.app.window(id) else { return };
        let old = w.frame;
        let (full_screen, maximized) = (w.full_screen, w.maximized);
        let next_to = self.windows.last().and_then(|l| {
            let f = self.app.window(l.id)?.frame?;
            Some([f[0] + 24.0, f[1] + 24.0, f[2], f[3]])
        });
        let frame = old.or(next_to);
        let size = frame.map_or((1100.0, 760.0), |f| (f[2].max(320.0) as f32, f[3].max(200.0) as f32));
        let system_bar = self.app.prefs.global().bool("system_title_bar", false);
        let wanted = Wanted {
            at: frame.map(|f| (f[0], f[1])).filter(|f| f.0 > -1e5 && f.1 > -1e5),
            size,
            maximized,
            full_screen,
            system_bar,
            startup: self.app.activation.clone(),
        };
        self.windows.push(Win {
            id,
            ui: Ui::new(id),
            placement: Placement::default(),
            placed: false,
            seen: true,
            dirty: true,
            waiting: false,
            due: None,
            generation: 0,
            title: String::new(),
            changed: Instant::now(),
            before: old,
            click: (Instant::now(), (-99.0, -99.0), Button::Left, 0),
            title_press: None,
            file_press: None,
            told: None,
        });
        self.display.borrow_mut().open(id, &wanted);
        // Many desktops give no events for a window that did not change.
        let events = self.display.borrow_mut().events();
        events.into_iter().for_each(|e| self.event(e));
        self.app.active_window = Some(id);
    }

    fn dialog(&mut self, window: WindowId, dialog: FileDialog, done: PathsDone) {
        // There is no dialog for both at once.
        if let FileDialog::Open { folders: true, files: true, multiple, directory } = dialog {
            let answer = move |app: &mut App, choice: usize| {
                let (folders, files) = (choice == 0, choice == 1);
                match choice {
                    0 | 1 => {
                        let dialog = FileDialog::Open { folders, files, multiple, directory };
                        app.effects.push(Effect::Dialog(window, dialog, done));
                    }
                    _ => done(app, vec![]),
                }
            };
            let buttons = ["Folder", "File", "Cancel"].map(str::to_owned).to_vec();
            let text = "Do you want to open a folder or a file?".to_owned();
            return self.app.effects.push(Effect::Ask(text, buttons, Box::new(answer)));
        }
        let Some(bus) = &mut self.bus else { return self.other_dialog(window, dialog, done) };
        let (title, choice) = match &dialog {
            FileDialog::Open { folders, multiple, directory, .. } => {
                let folders = *folders;
                let title = if folders { "Open Folder" } else { "Open File" };
                (title, Choice::Open { folders, multiple: *multiple, directory: directory.clone() })
            }
            FileDialog::Save { directory, name } => {
                ("Save File", Choice::Save { directory: directory.clone(), name: name.clone() })
            }
        };
        let parent = self.display.borrow_mut().handle(window);
        let id = bus.choose(&parent, title, &choice);
        self.dialogs.insert(id, (window, dialog, done));
    }

    /// Without the usual dialogs, others may be installed. Else the path has to
    /// be written.
    fn other_dialog(&mut self, window: WindowId, dialog: FileDialog, done: PathsDone) {
        if let Some(command) = desktop::dialog_command(&dialog) {
            thread_local! {
                static WAITING: RefCell<HashMap<u64, PathsDone>> = RefCell::default();
                static NEXT: Cell<u64> = const { Cell::new(0) };
            }
            let id = NEXT.replace(NEXT.get() + 1);
            WAITING.with(|w| w.borrow_mut().insert(id, done));
            let handle = self.app.handle();
            std::thread::spawn(move || {
                let paths = desktop::run_dialog(command);
                // Only the number may go to the thread and back.
                handle.post(move |app| {
                    if let Some(done) = WAITING.with(|w| w.borrow_mut().remove(&id)) {
                        done(app, paths);
                    }
                });
            });
            return;
        }
        let (caption, directory, name) = match &dialog {
            FileDialog::Open { directory, .. } => ("Path to open", directory, ""),
            FileDialog::Save { directory, name } => ("Path to save to", directory, &name[..]),
        };
        let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let folder = directory.clone().unwrap_or_else(home);
        let mut text = folder.join(name).to_string_lossy().into_owned();
        // Mostly only the name is another one.
        let end = text.len() - name.rfind('.').filter(|i| *i > 0).map_or(0, |i| name.len() - i);
        let selected = Region::new(text.len() - name.len(), end);
        if name.is_empty() && !text.ends_with('/') {
            text.push('/');
        }
        let is_new = matches!(dialog, FileDialog::Save { .. });
        let done = Rc::new(Cell::new(Some(done)));
        let cancel = done.clone();
        let enter = move |app: &mut App, text: String| {
            let Some(done) = done.take() else { return };
            let path = match text.strip_prefix("~/") {
                _ if text.trim().is_empty() => return done(app, vec![]),
                Some(rest) => home().join(rest),
                None => folder.join(text),
            };
            if is_new && path.is_dir() {
                done(app, vec![]);
                let text = format!("{} is a folder.", path.display());
                return app.effects.push(Effect::Ask(text, vec!["OK".into()], Box::new(|_, _| {})));
            }
            if !is_new || !path.exists() {
                return done(app, vec![path]);
            }
            let text = format!("{} already exists. Do you want to replace it?", path.display());
            let answer =
                move |app: &mut App, choice| done(app, if choice == 0 { vec![path] } else { vec![] });
            let buttons = ["Replace", "Cancel"].map(str::to_owned).to_vec();
            app.effects.push(Effect::Ask(text, buttons, Box::new(answer)));
        };
        let cancel = move |app: &mut App| {
            if let Some(done) = cancel.take() {
                done(app, vec![]);
            }
        };
        quick::input(&mut self.app, window, caption, &text, Box::new(enter), Some(Box::new(cancel)));
        if let Some(v) = self.app.window(window).and_then(|w| w.focused_view()).filter(|_| is_new) {
            self.app.select(v, vec![selected]);
        }
    }

    /// Shows all fonts for code in a list, and the text in the one that is
    /// selected.
    fn choose_font(&mut self, name: &str, size: Option<f64>, done: FontDone) {
        let Some(w) = self.app.active_window else { return done(&mut self.app, None) };
        let names: Rc<Vec<String>> = Rc::new(crate::fonts::monospaced_families());
        let old = name.to_owned();
        let size = size.unwrap_or(12.0);
        let selected = names.iter().position(|n| *n == old).unwrap_or(0);
        let items = names.iter().map(|n| quick::Item::new(n)).collect();
        let (picks, shows) = (names.clone(), names);
        let (pick_done, show_done) = (done.clone(), done.clone());
        let pick = move |app: &mut App, i: usize| pick_done(app, Some((picks[i].clone(), size)));
        let last = Cell::new(selected);
        let show = move |app: &mut App, i: usize| {
            if last.replace(i) != i {
                show_done(app, Some((shows[i].clone(), size)));
            }
        };
        let cancel = move |app: &mut App| done(app, Some((old, size)));
        quick::show_with(
            &mut self.app,
            w,
            "Select a font",
            items,
            selected,
            Box::new(pick),
            Some(Rc::new(show)),
            Some(Box::new(cancel)),
        );
    }
}
