//! Connects the editor with AppKit: the run loop, windows and what the editor
//! asks the system to do.

use crate::fonts::{Fonts, ViewFont};
use crate::keys;
use crate::menubar;
use crate::metal::{Device, Picture, Renderer, set_reclaimable};
use crate::view::{self, RemexView};
use crate::watch::Watcher;
use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopActivity, CFRunLoopObserver, CFRunLoopSource,
    CFRunLoopSourceContext, CFRunLoopTimer, kCFRunLoopCommonModes,
};
use objc2_foundation::*;
use objc2_quartz_core::{CATransaction, kCACornerCurveContinuous};
use remex_config::{Settings, Value};
use remex_editor::app::{ChoiceDone, FileDialog, FontDone, PathsDone};
use remex_editor::layout::Measure;
use remex_editor::prefs::Prefs;
use remex_editor::preload::Preloaded;
use remex_editor::spell::Checked;
use remex_editor::{App, Effect, Platform, WindowId};
use remex_ui::scene::kind;
use remex_ui::{Instance, Ui};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::ptr::{NonNull, null_mut};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// How to start.
pub struct Options {
    /// Comes from [`remex_editor::preload::start`].
    pub preloaded: Receiver<Preloaded>,
    /// Opens files, on another thread.
    pub open: Box<dyn FnOnce(&mut App) + Send>,
    /// Adds what belongs to the main thread.
    pub plugins: Box<dyn FnOnce(&mut App)>,
}

pub struct Win {
    pub id: WindowId,
    pub ui: Ui,
    pub(crate) ns: Retained<NSWindow>,
    view: Retained<RemexView>,
    dirty: bool,
    /// The last change came from input, so more is likely to follow.
    busy: bool,
    /// When to draw again if nothing happens before.
    due: Option<Instant>,
    /// State of the atlas that the scene was made for.
    generation: u64,
    shown: bool,
    /// Frames without changes since the display link runs.
    idle: u32,
    /// The scene is there already, and when to draw again.
    drawn: Option<Option<Duration>>,
    /// The title bar is still missing.
    bare: bool,
    presented: Instant,
    /// The last frame, which the window shows.
    picture: Option<Picture>,
    /// When nothing happened for long enough to free memory.
    rest: Option<Instant>,
    /// Steps taken since then.
    rested: u8,
    title: (String, Option<PathBuf>, bool),
    chrome: Option<[f32; 4]>,
}

/// A window that does not change for this long gives back memory. The next
/// frame needs 2 ms more to get it again.
const PAUSE: Duration = Duration::from_secs(2);

pub struct Shell {
    pub app: App,
    pub windows: Vec<Win>,
    fonts: Rc<Fonts>,
    renderer: Option<Renderer>,
    device: Option<Receiver<Result<Device, String>>>,
    watcher: Option<Watcher>,
    delegate: Retained<Delegate>,
    quitting: bool,
    /// A key was pressed since the last frame.
    pub(crate) pressed: bool,
    pub(crate) tab_drag: Option<crate::tabs::TabDrag>,
    /// The first window, until it is shown.
    first: Option<First>,
}

struct First {
    ns: Retained<NSWindow>,
    ui: Ui,
    next: Option<Duration>,
}

/// The state with the first scene, made while AppKit starts.
struct Prepared {
    app: App,
    fonts: Rc<Fonts>,
    ui: Option<(Ui, Option<Duration>)>,
}

/// Where the first scene goes.
struct Place {
    size: (f32, f32),
    scale: f32,
}

struct Moved<T>(T);

// Safety: only for `Prepared`. The thread that makes it is joined, so nothing
// of it is left there: no reference and nothing local to the thread.
unsafe impl<T> Send for Moved<T> {}

type Job = Box<dyn FnOnce(&mut Shell)>;

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    static LATER: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static TIMER: RefCell<Option<CFRetained<CFRunLoopTimer>>> = const { RefCell::new(None) };
    /// When the timer fires, since setting it takes a while.
    static TIMER_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    static PUMPING: Cell<bool> = const { Cell::new(false) };
}

/// Runs code with the state. AppKit calls back from many places, also while
/// the state is in use: then nothing happens.
pub fn with<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs code once the state is free, before the run loop sleeps.
pub fn later(f: impl FnOnce(&mut Shell) + 'static) {
    LATER.with(|l| l.borrow_mut().push_back(Box::new(f)));
    CFRunLoop::main().expect("there is one").wake_up();
}

struct Mac {
    fonts: Rc<Fonts>,
    waker: Arc<dyn Fn() + Send + Sync>,
}

impl Platform for Mac {
    fn measure(&self, s: &Settings) -> Rc<dyn Measure> {
        Rc::new(ViewFont::new(self.fonts.clone(), s))
    }

    fn clipboard(&self) -> Option<String> {
        let text = NSPasteboard::generalPasteboard().stringForType(unsafe { NSPasteboardTypeString })?;
        Some(text.to_string())
    }

    fn set_clipboard(&self, text: &str) {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.waker.clone()
    }

    fn check_spelling(&self, texts: Vec<String>, language: Option<String>, done: Checked) {
        crate::spelling::check(&texts, language, done);
    }

    fn suggest_spelling(&self, word: &str, language: Option<String>) -> Vec<String> {
        crate::spelling::suggest(word, language)
    }

    fn spelling_languages(&self) -> Vec<String> {
        crate::spelling::languages()
    }
}

/// A source that wakes the main thread, whichever thread signals it.
fn waker() -> Arc<dyn Fn() + Send + Sync> {
    struct Source(CFRetained<CFRunLoopSource>);
    // Safety: sources may be signalled from any thread.
    unsafe impl Send for Source {}
    unsafe impl Sync for Source {}
    unsafe extern "C-unwind" fn nothing(_: *mut std::ffi::c_void) {}
    let mut context = CFRunLoopSourceContext {
        version: 0,
        info: null_mut(),
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(nothing),
    };
    let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }.expect("a run loop source");
    let main = CFRunLoop::main().expect("there is one");
    main.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
    let source = Source(source);
    Arc::new(move || {
        let source = &source;
        source.0.signal();
        if let Some(main) = CFRunLoop::main() {
            main.wake_up();
        }
    })
}

fn system_is_dark() -> bool {
    let key = ns_string!("AppleInterfaceStyle");
    NSUserDefaults::standardUserDefaults().stringForKey(key).is_some_and(|s| s.to_string() == "Dark")
}

/// Height of a title bar and where its buttons end. If the system says
/// otherwise, the first scene is drawn again.
const TITLE_BAR: (f32, f32) = (32.0, 81.0);

/// Creates the state and draws the first window, whose frame it asks for.
fn prepare(
    preloaded: Receiver<Preloaded>,
    open: Box<dyn FnOnce(&mut App) + Send>,
    wanted: Sender<Option<[f64; 4]>>,
    place: Receiver<Place>,
) -> Moved<Prepared> {
    let fonts = Rc::new(Fonts::default());
    let mut preloaded = preloaded.recv().expect("the thread that loads packages works");
    let session = preloaded.session.take();
    let _ = wanted.send(session.as_ref().and_then(remex_editor::project::first_frame));
    let mut prefs = Prefs::from_preloaded(preloaded);
    prefs.dark = system_is_dark();
    let mut app = App::new(prefs, Box::new(Mac { fonts: fonts.clone(), waker: waker() }));
    let restored = session.is_some_and(|s| app.restore(&s));
    if !restored || app.windows.is_empty() {
        app.new_window();
    }
    let first = app.windows.first().map(|w| w.id);
    open(&mut app);
    let ui = first.zip(place.recv().ok()).map(|(id, place)| {
        let mut ui = Ui::new(id);
        (ui.size, ui.scale, ui.title_bar, ui.key) = (place.size, place.scale, TITLE_BAR, true);
        let next = ui.draw(&mut app, &*fonts);
        (ui, next)
    });
    Moved(Prepared { app, fonts, ui })
}

/// Lets AppKit do early, and on other threads, what it does only once and
/// would do for the first window. All of this may be used from any thread.
fn warm_up_appkit() {
    // The connection to the window server.
    soon(|| {
        objc2_core_graphics::CGMainDisplayID();
    });
    // Formats of pictures, for the buttons of the window.
    soon(|| autoreleasepool(|_| drop(NSImage::imageTypes())));
    soon(|| {
        autoreleasepool(|_| {
            for name in unsafe { [NSAppearanceNameDarkAqua, NSAppearanceNameAqua] } {
                drop(NSAppearance::appearanceNamed(name));
            }
            drop(NSFont::titleBarFontOfSize(13.0));
            drop(NSColor::controlTextColor().colorUsingColorSpace(&NSColorSpace::genericGrayColorSpace()));
        });
    });
}

/// Starts a thread that matters as much as the main one.
fn soon<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<T> {
    std::thread::spawn(|| {
        // Safety: this only concerns the thread itself.
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
        f()
    })
}

/// Runs the application until it quits.
pub fn run(o: Options) {
    let mtm = MainThreadMarker::new().expect("called from the main thread");
    let (tx, device) = channel();
    let (wanted, frame) = channel();
    let (place, placed) = channel();
    warm_up_appkit();
    let prepared = soon(move || prepare(o.preloaded, o.open, wanted, placed));
    soon(move || drop(tx.send(Device::new())));
    // Core Text loads its fonts while AppKit starts.
    soon(crate::fonts::warm_up);
    register_defaults();
    let ns = NSApplication::sharedApplication(mtm);
    ns.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let delegate = Delegate::new(mtm);
    ns.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let frame = place_window(mtm, frame.recv().ok().flatten());
    let scale = NSScreen::mainScreen(mtm).map_or(2.0, |s| s.backingScaleFactor()) as f32;
    let _ = place.send(Place { size: (frame.size.width as f32, frame.size.height as f32), scale });
    let first = bare_window(mtm, frame);
    let Ok(Moved(Prepared { mut app, fonts, ui })) = prepared.join() else {
        fatal("Remex could not load its settings.")
    };
    (o.plugins)(&mut app);
    let shell = Shell {
        app,
        windows: vec![],
        fonts,
        renderer: None,
        device: Some(device),
        watcher: None,
        delegate: delegate.clone(),
        quitting: false,
        pressed: false,
        tab_drag: None,
        first: ui.map(|(ui, next)| First { ns: first, ui, next }),
    };
    SHELL.with(|s| s.replace(Some(shell)));
    start_pump();
    pump();
    menubar::install(mtm, &delegate);
    send_keys_directly(mtm);
    #[allow(deprecated)]
    ns.activateIgnoringOtherApps(true);
    CATransaction::flush();
    later(|s| {
        s.app.load_metadata();
        s.watch();
    });
    ns.run();
}

/// Gives keys directly to editor windows. The system would look for them in all
/// menus first, and make its own menus for that at the first key.
fn send_keys_directly(mtm: MainThreadMarker) {
    let handler = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        // Safety: the event lives as long as this call.
        let event = unsafe { e.as_ref() };
        let window = event.window(mtm).filter(|w| w.isKeyWindow() && w.attachedSheet().is_none());
        let Some((w, view)) = window.and_then(|w| Some((w.clone(), view::of_window(&w)?))) else {
            return e.as_ptr();
        };
        // Who gave a menu item another key wants that more than any key map.
        if menubar::run_custom(mtm, event) {
            return null_mut();
        }
        // The same goes for services. If there is none for the key now, it comes
        // back as a normal key press.
        if keys::is_for_service(event) {
            view.leave_to_system();
            return e.as_ptr();
        }
        if !keys::may_be_in_menu(event) {
            w.sendEvent(event);
            return null_mut();
        }
        if view.shortcut_first(event) { null_mut() } else { e.as_ptr() }
    });
    // Safety: the handler returns the event it got, or nothing.
    let monitor =
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };
    // It is there until the application ends.
    std::mem::forget(monitor);
}

fn register_defaults() {
    // Holding a key repeats it instead of showing accents.
    let no = NSNumber::new_bool(false);
    // The session has the windows. The system would bring back dialogs, too,
    // also after a crash.
    let keys = [
        ns_string!("ApplePressAndHoldEnabled"),
        ns_string!("NSAutomaticWindowAnimationsEnabled"),
        ns_string!("ApplePersistence"),
    ];
    let d = NSDictionary::from_slices(&keys, &[no.as_ref(); 3]);
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&d) };
}

unsafe extern "C-unwind" fn before_waiting(
    _: *mut CFRunLoopObserver,
    _: CFRunLoopActivity,
    _: *mut std::ffi::c_void,
) {
    pump();
}

unsafe extern "C-unwind" fn timer_fired(_: *mut CFRunLoopTimer, _: *mut std::ffi::c_void) {
    TIMER_AT.set(None);
}

/// Work happens right before the run loop would sleep, after all events.
fn start_pump() {
    let main = CFRunLoop::main().expect("there is one");
    unsafe {
        let activity = CFRunLoopActivity::BeforeWaiting.0;
        let o = CFRunLoopObserver::new(None, activity, true, 0, Some(before_waiting), null_mut());
        main.add_observer(o.as_deref(), kCFRunLoopCommonModes);
        // Fires far in the future until it is needed.
        let t = CFRunLoopTimer::new(None, 1e10, 1e10, 0, 0, Some(timer_fired), null_mut());
        main.add_timer(t.as_deref(), kCFRunLoopCommonModes);
        TIMER.with(|x| x.replace(t));
    }
}

fn pump() {
    if PUMPING.replace(true) {
        return;
    }
    autoreleasepool(|_| {
        for _ in 0..20 {
            while let Some(job) = LATER.with(|l| l.borrow_mut().pop_front()) {
                if with(job).is_none() {
                    break;
                }
            }
            let Some(effects) = with(|s| {
                s.app.run_tasks();
                std::mem::take(&mut s.app.effects)
            }) else {
                break;
            };
            let more = !effects.is_empty();
            // The state is free here: AppKit may call back.
            PUMPING.set(false);
            effects.into_iter().for_each(run_effect);
            PUMPING.set(true);
            if !more && LATER.with(|l| l.borrow().is_empty()) {
                break;
            }
        }
        let next = with(Shell::frames).flatten();
        TIMER.with(|t| {
            if TIMER_AT.replace(next) == next {
                return;
            }
            if let Some(t) = &*t.borrow() {
                let at = next.map_or(1e10, |n| {
                    CFAbsoluteTimeGetCurrent() + n.saturating_duration_since(Instant::now()).as_secs_f64()
                });
                t.set_next_fire_date(at);
            }
        });
    });
    PUMPING.set(false);
}

impl Shell {
    pub fn delegate(&self) -> Retained<Delegate> {
        self.delegate.clone()
    }

    pub fn window(&mut self, id: WindowId) -> Option<&mut Win> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn renderer(&mut self) -> &Renderer {
        if let Some(rx) = self.device.take() {
            match rx.recv().unwrap_or_else(|_| Err("the graphics thread stopped".into())) {
                Ok(d) => self.renderer = Some(Renderer::new(d)),
                Err(e) => fatal(&format!("Remex cannot draw: {e}.")),
            }
        }
        self.renderer.as_ref().expect("created above")
    }

    /// Draws what changed. Returns when there is something to do next.
    fn frames(&mut self) -> Option<Instant> {
        if std::mem::take(&mut self.app.redraw) {
            self.windows.iter_mut().for_each(|w| (w.dirty, w.busy) = (true, true));
        }
        let now = Instant::now();
        let pressed = std::mem::take(&mut self.pressed);
        let mut next = self.app.next_timer();
        for i in 0..self.windows.len() {
            let w = &mut self.windows[i];
            if w.rest.take_if(|r| *r <= now).is_some() {
                w.rest();
                self.renderer.iter().for_each(Renderer::rest);
            }
            next = next.into_iter().chain(w.rest).min();
            // A window that nobody sees waits until it is shown again.
            if !w.is_visible() {
                continue;
            }
            let id = w.id;
            if !w.dirty && w.due.is_some_and(|d| d <= now) && !self.blink(id) {
                self.windows[i].dirty = true;
            }
            let w = &self.windows[i];
            let running = w.view.ivars().link.borrow().as_ref().is_some_and(|l| !l.isPaused());
            // While frames follow each other the display sets the pace. Only what
            // a key does appears at once, but not more often than can be shown.
            let at_once = pressed && !w.ui.is_moving() && w.presented.elapsed() > Duration::from_millis(12);
            if w.dirty && (!running || at_once) {
                self.draw_now(id, false);
            }
            if let Some(d) = self.windows[i].due {
                next = Some(next.map_or(d, |n| n.min(d)));
            }
        }
        next
    }

    /// The display is ready for another frame.
    pub fn tick(&mut self, id: WindowId) {
        let animated = self.app.views.values().any(|v| v.shown_y != v.scroll.1);
        if std::mem::take(&mut self.app.redraw) || animated {
            self.windows.iter_mut().for_each(|w| w.dirty = true);
        }
        let app = &mut self.app;
        let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
        if !w.is_visible() {
            return w.set_running(false);
        }
        w.dirty |= w.ui.tick(app);
        let (dirty, idle) = (w.dirty, w.idle);
        if dirty || w.due.is_some_and(|d| d <= Instant::now()) && !self.blink(id) {
            self.draw_now(id, false);
        }
        let Some(w) = self.window(id) else { return };
        if dirty || w.ui.is_moving() {
            w.idle = 0;
        } else {
            w.idle = idle + 1;
            if w.idle > 10 {
                w.set_running(false);
            }
        }
    }

    /// Lets the carets blink without a new scene, and if possible without
    /// drawing. Returns whether that was enough.
    fn blink(&mut self, id: WindowId) -> bool {
        let generation = remex_ui::Backend::generation(&*self.fonts);
        let (app, renderer) = (&self.app, &self.renderer);
        let (Some(w), Some(renderer)) = (self.windows.iter_mut().find(|w| w.id == id), renderer) else {
            return false;
        };
        // The scene points to glyphs that may have moved.
        if !w.shown || w.generation != generation {
            return false;
        }
        if !w.view.has_lifted_carets()
            && let Some(carets) = w.ui.lift_carets()
        {
            w.view.lift_carets(&carets, w.ui.scale);
            if !w.present(renderer, &self.fonts, false) {
                return false;
            }
        }
        if w.view.has_lifted_carets() {
            let Some(blink) = w.ui.blink_lifted(app) else { return false };
            w.view.blink(&blink);
            w.due = blink.next.map(|n| Instant::now() + n);
            return true;
        }
        let Some(next) = w.ui.blink(app) else { return false };
        w.due = Some(Instant::now() + next);
        w.present(renderer, &self.fonts, false)
    }

    pub fn draw_now(&mut self, id: WindowId, with_window: bool) {
        self.renderer();
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        let (app, fonts) = (&mut self.app, &self.fonts);
        let w = &mut self.windows[i];
        if w.ui.size.0 < 1.0 || w.ui.size.1 < 1.0 {
            return;
        }
        w.dirty = false;
        w.ui.key = !w.shown || w.ns.isKeyWindow();
        let bar = if w.bare { TITLE_BAR } else { title_bar(&w.ns) };
        let next = match w.drawn.take() {
            Some(next) if w.ui.title_bar == bar => next,
            _ => {
                w.ui.title_bar = bar;
                w.ui.draw(app, &**fonts)
            }
        };
        w.due = next.map(|d| Instant::now() + d);
        if w.bare {
            paint_window_buttons(&mut w.ui);
        }
        let layer = &w.view.ivars().layer;
        let sync = with_window || !w.shown;
        layer.setPresentsWithTransaction(sync);
        // Without waiting for the display the effect of a key is seen 8 ms
        // earlier. But the screen may show halves of two frames then, which can
        // be seen when text moves, and always in full screen.
        let full_screen = w.ns.styleMask().contains(NSWindowStyleMask::FullScreen);
        let wait = full_screen || w.ui.is_scrolling();
        if layer.displaySyncEnabled() != wait {
            layer.setDisplaySyncEnabled(wait);
        }
        w.presented = Instant::now();
        let renderer = self.renderer.as_ref().expect("created above");
        if layer.device().is_none() {
            layer.setDevice(Some(&renderer.device.device));
        }
        w.generation = remex_ui::Backend::generation(&**fonts);
        w.view.drop_carets();
        let ok = w.present(renderer, fonts, sync);
        // Without a surface to draw to, try again soon.
        if !ok {
            w.dirty = true;
            w.due = Some(Instant::now() + Duration::from_millis(16));
        }
        // The display link then avoids drawing more often than can be shown.
        if w.shown && (w.ui.is_moving() || std::mem::take(&mut w.busy)) {
            w.set_running(true);
        }
        w.update_title(app);
    }

    pub fn resized(&mut self, id: WindowId, size: (f32, f32), scale: f32) {
        let Some(w) = self.window(id) else { return };
        if (w.ui.size, w.ui.scale) != (size, scale) {
            (w.ui.size, w.ui.scale) = (size, scale);
            w.dirty = true;
            if w.shown {
                self.draw_now(id, true);
            }
        }
    }

    /// Watches the folders that matter now.
    pub fn watch(&mut self) {
        let folders = self.app.watched();
        self.watcher
            .get_or_insert_with(|| {
                Watcher::new(Box::new(|paths| later(move |s| s.app.files_changed(&paths))))
            })
            .watch(folders);
    }

    fn save_frame(&mut self, id: WindowId) {
        let Some(w) = self.window(id) else { return };
        let f = w.ns.frame();
        let frame = [f.origin.x, f.origin.y, f.size.width, f.size.height];
        if let Some(w) = self.app.window_mut(id).filter(|w| !w.full_screen) {
            w.frame = Some(frame);
        }
    }
}

impl Win {
    fn is_visible(&self) -> bool {
        !self.shown || self.ns.occlusionState().contains(NSWindowOcclusionState::Visible)
    }

    /// Shows the scene. Returns whether there was an image to draw to.
    fn present(&mut self, renderer: &Renderer, fonts: &Fonts, sync: bool) -> bool {
        if std::mem::take(&mut self.rested) > 0 {
            self.view.size_images(false);
        }
        let layer = &self.view.ivars().layer;
        let new = renderer.present(&self.ui.scene, &fonts.atlas, self.generation, layer, sync);
        let ok = new.is_some();
        self.picture = new.or(self.picture.take());
        self.rest = Some(Instant::now() + PAUSE);
        ok
    }

    /// Nobody sees a window in the Dock or of a hidden application, not even
    /// in Mission Control.
    fn is_away(&self) -> bool {
        let hidden = || NSApplication::sharedApplication(self.ns.mtm()).isHidden();
        !self.is_visible() && (self.ns.isMiniaturized() || hidden())
    }

    /// Frees all images but the one that is shown, and lets the system take
    /// that one too if nobody sees it.
    fn rest(&mut self) {
        self.rest = None;
        if self.rested == 0 {
            self.view.size_images(true);
        } else {
            // The window server gives images back when it hears of other
            // changes, and not always at the first one.
            let layer = &self.view.ivars().layer;
            for opaque in [false, true] {
                layer.setOpaque(opaque);
                CATransaction::flush();
            }
        }
        let away = self.is_away();
        self.picture.iter().for_each(|p| set_reclaimable(p, away));
        self.rested += 1;
        if self.rested < 4 {
            self.rest = Some(Instant::now() + Duration::from_secs(1));
        }
    }

    /// The window appeared, or nobody sees it anymore.
    fn seen(&mut self) {
        if self.is_away() {
            // An idle window has taken all the steps already.
            self.rested = self.rested.min(1);
            self.rest();
        } else {
            self.picture.iter().for_each(|p| set_reclaimable(p, false));
        }
        self.dirty = true;
    }

    fn set_running(&mut self, on: bool) {
        if on {
            self.idle = 0;
        }
        if let Some(l) = &*self.view.ivars().link.borrow() {
            l.setPaused(!on);
        }
    }

    fn update_title(&mut self, app: &App) {
        let Some(window) = app.window(self.id) else { return };
        let view = window.active_view();
        let folder = window.side_bar.folders.first().and_then(|f| f.path.file_name());
        let project = window.project_file.as_ref().and_then(|p| p.file_stem()).or(folder);
        let project = project.map(|p| p.to_string_lossy().into_owned());
        let name = view.map(|v| app.buffer(v).title());
        let title = match (name, project) {
            (Some(n), Some(p)) => format!("{n} — {p}"),
            (Some(n), None) => n,
            (None, Some(p)) => p,
            (None, None) => "Remex".into(),
        };
        // Tabs take the place of the title and its icon. The title is still in
        // the Window menu.
        let tabs = window.has_tab_bar() && self.ui.title_bar.0 > 0.0;
        let file = view.filter(|_| !tabs).and_then(|v| app.buffer(v).file.clone());
        let dirty = view.is_some_and(|v| app.buffer(v).is_dirty() && !app.buffer(v).scratch);
        let new = (title, file, dirty);
        if new != self.title {
            self.ns.setTitle(&NSString::from_str(&new.0));
            let url = new.1.as_ref().map(|f| file_url(f));
            self.ns.setRepresentedURL(url.as_deref());
            self.ns.setDocumentEdited(new.2);
            self.title = new;
        }
        let title = if tabs { NSWindowTitleVisibility::Hidden } else { NSWindowTitleVisibility::Visible };
        if self.ns.titleVisibility() != title {
            self.ns.setTitleVisibility(title);
        }
        let c = self.ui.title_color();
        let color = [c.r, c.g, c.b, c.a];
        if self.chrome != Some(color) {
            self.chrome = Some(color);
            let [r, g, b] = [c.r, c.g, c.b].map(f64::from);
            self.ns.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)));
            let name =
                unsafe { if c.brightness() < 0.5 { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
            self.ns.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        }
    }
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
}

fn fatal(text: &str) -> ! {
    eprintln!("remex: {text}");
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(text));
        alert.runModal();
    }
    std::process::exit(1)
}

// Effects

fn run_effect(e: Effect) {
    let mtm = MainThreadMarker::new().expect("effects run on the main thread");
    let ns_window = |id| with(|s| s.window(id).map(|w| w.ns.clone())).flatten();
    match e {
        Effect::OpenWindow(id) => open_window(mtm, id),
        Effect::CloseWindow(id) => {
            let w =
                with(|s| s.windows.iter().position(|w| w.id == id).map(|i| s.windows.remove(i))).flatten();
            if let Some(w) = w {
                if let Some(l) = w.view.ivars().link.take() {
                    l.invalidate();
                }
                w.ns.setDelegate(None);
                w.ns.close();
            }
        }
        Effect::BringToFront(id) => {
            if let Some(w) = ns_window(id) {
                w.makeKeyAndOrderFront(None);
                #[allow(deprecated)]
                NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            }
        }
        Effect::Dialog(id, dialog, done) => file_dialog(mtm, ns_window(id), dialog, done),
        Effect::Ask(text, buttons, done) => ask(mtm, &text, &buttons, done),
        Effect::ChooseFont(name, size, done) => choose_font(mtm, &name, size, done),
        Effect::OpenUrl(url) => {
            if let Some(u) = NSURL::URLWithString(&NSString::from_str(&url)) {
                NSWorkspace::sharedWorkspace().openURL(&u);
            }
        }
        Effect::Reveal(p) => {
            NSWorkspace::sharedWorkspace()
                .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(&p)]));
        }
        Effect::Trash(p) => {
            let done = RcBlock::new(move |_, _| later(|s| s.app.redraw = true));
            let urls = NSArray::from_retained_slice(&[file_url(&p)]);
            NSWorkspace::sharedWorkspace().recycleURLs_completionHandler(&urls, Some(&done));
        }
        Effect::ContextMenu(id, name) => {
            let found = with(|s| {
                let w = s.window(id)?;
                let at = w.ui.mouse_position().unwrap_or((20.0, 20.0));
                Some((w.view.clone(), at))
            });
            if let Some((view, at)) = found.flatten() {
                menubar::pop_up(mtm, id, &name, &view, NSPoint::new(f64::from(at.0), f64::from(at.1)));
            }
        }
        Effect::FullScreen(id) => {
            if let Some(w) = ns_window(id) {
                w.toggleFullScreen(None);
            }
        }
        Effect::MenuChanged => {
            with(|s| {
                if s.watcher.is_some() {
                    s.watch();
                }
            });
        }
        Effect::ThemeChanged => drop(with(|s| {
            s.app.redraw = true;
            s.windows.iter_mut().for_each(|w| w.chrome = None);
        })),
        Effect::Quit => {
            with(|s| s.quitting = true);
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
}

/// Where a window goes: to its old place if that is still on a screen, or
/// next to the one in front.
fn place_window(mtm: MainThreadMarker, old: Option<[f64; 4]>) -> NSRect {
    let on_screen = |f: &[f64; 4]| {
        let r = NSRect::new(NSPoint::new(f[0], f[1]), NSSize::new(f[2], f[3]));
        let shows = |s: &NSScreen| {
            let v = s.visibleFrame();
            r.origin.x < v.origin.x + v.size.width - 80.0
                && r.origin.x + r.size.width > v.origin.x + 80.0
                && r.origin.y + r.size.height > v.origin.y + 60.0
                && r.origin.y + r.size.height < v.origin.y + v.size.height + 60.0
        };
        NSScreen::screens(mtm).iter().any(|s| shows(&s)).then_some(r)
    };
    if let Some(r) = old.as_ref().and_then(on_screen) {
        return r;
    }
    if let Some(f) = with(|s| s.windows.last().map(|w| w.ns.frame())).flatten() {
        return NSRect::new(NSPoint::new(f.origin.x + 24.0, f.origin.y - 24.0), f.size);
    }
    let screen = NSScreen::mainScreen(mtm).map_or(NSRect::ZERO, |s| s.visibleFrame());
    let (w, h) = (1100.0f64.min(screen.size.width * 0.8), 760.0f64.min(screen.size.height * 0.85));
    let middle = NSPoint::new(
        screen.origin.x + (screen.size.width - w) / 2.0,
        screen.origin.y + (screen.size.height - h) * 0.6,
    );
    NSRect::new(middle, NSSize::new(w.floor(), h.floor()))
}

/// A window without anything of the system. Adding the title bar later takes
/// AppKit less time than making a window that has one.
fn bare_window(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSWindow> {
    // Safety: the window is not released when it closes.
    let ns = unsafe {
        let ns = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        );
        ns.setReleasedWhenClosed(false);
        ns
    };
    ns.setAnimationBehavior(NSWindowAnimationBehavior::None);
    ns
}

fn add_title_bar(ns: &NSWindow) {
    let frame = ns.frame();
    // The content is as large as the window.
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    ns.setStyleMask(style);
    ns.setFrame_display(frame, false);
    ns.setTitlebarAppearsTransparent(true);
    ns.setTabbingMode(NSWindowTabbingMode::Disallowed);
    ns.setRestorable(false);
    ns.setMinSize(NSSize::new(320.0, 200.0));
    ns.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
    ns.setAcceptsMouseMovedEvents(true);
}

/// The buttons for closing, minimizing and zooming, as the system draws them
/// until the application is active.
fn paint_window_buttons(ui: &mut Ui) {
    let v = if ui.title_color().brightness() < 0.5 { 1.0 } else { 0.0 };
    for x in [9.0, 32.0, 55.0] {
        ui.scene.instances.push(Instance {
            rect: [x, 9.0, 14.0, 14.0].map(|v| v * ui.scale),
            clip: [0.0, 0.0, 1e5, 1e5],
            uv: [0.0; 4],
            color: [v, v, v, 0.15],
            shape: [7.0 * ui.scale, 0.0, kind::RECT, 0.0],
        });
    }
}

/// Shows the first picture before AppKit makes the title bar, which takes it as
/// long as everything that we do. Buttons and round corners are part of the
/// picture until the real ones replace them a frame later.
fn show_bare(ns: &NSWindow, view: &RemexView, id: WindowId) {
    let (background, layer) = (ns.backgroundColor(), &view.ivars().layer);
    ns.setOpaque(false);
    ns.setBackgroundColor(Some(&NSColor::clearColor()));
    ns.setHasShadow(true);
    layer.setCornerRadius(16.0);
    layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
    layer.setMasksToBounds(true);
    with(|s| {
        if let Some(w) = s.window(id) {
            w.bare = true;
        }
        s.draw_now(id, true);
    });
    ns.orderFrontRegardless();
    CATransaction::flush();
    layer.setCornerRadius(0.0);
    layer.setMasksToBounds(false);
    ns.setOpaque(true);
    ns.setBackgroundColor(Some(&background));
}

fn open_window(mtm: MainThreadMarker, id: WindowId) {
    let Some((old, delegate, first)) = with(|s| {
        let old = s.app.window(id)?.frame;
        let first = s.first.take_if(|f| f.ui.window == id);
        Some((old, s.delegate.clone(), first))
    })
    .flatten() else {
        return;
    };
    let (ns, mut ui, drawn) = match first {
        Some(f) => (f.ns, f.ui, Some(f.next)),
        None => (bare_window(mtm, place_window(mtm, old)), Ui::new(id), None),
    };
    // Older systems have other corners and buttons.
    let bare = drawn.is_some() && objc2::available!(macos = 26.0);
    if !bare {
        add_title_bar(&ns);
    }
    let bounds = ns.contentRectForFrameRect(ns.frame());
    let view = RemexView::new(mtm, id, NSRect::new(NSPoint::ZERO, bounds.size));
    let scale = ns.backingScaleFactor() as f32;
    let size = (bounds.size.width as f32, bounds.size.height as f32);
    let drawn = drawn.filter(|_| (ui.size, ui.scale) == (size, scale));
    (ui.size, ui.scale) = (size, scale);
    let win = Win {
        id,
        ui,
        ns: ns.clone(),
        view: view.clone(),
        dirty: true,
        busy: false,
        due: None,
        generation: 0,
        shown: false,
        idle: 0,
        drawn,
        bare: false,
        presented: Instant::now(),
        picture: None,
        rest: None,
        rested: 0,
        title: Default::default(),
        chrome: None,
    };
    with(|s| s.windows.push(win));
    ns.setContentView(Some(&view));
    view.fit_layer();
    if bare {
        show_bare(&ns, &view, id);
        add_title_bar(&ns);
        with(|s| s.window(id).map(|w| (w.bare, w.chrome) = (false, None)));
    }
    // Only now, since a new title bar takes the keys away from the view.
    ns.makeFirstResponder(Some(&view));
    // The first frame is ready before the window appears.
    with(|s| {
        s.draw_now(id, true);
        s.window(id).expect("just added").shown = true;
        s.app.active_window = Some(id);
    });
    ns.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    ns.makeKeyAndOrderFront(None);
    // Now, and not when everything else is done.
    CATransaction::flush();
    with(|s| s.save_frame(id));
    first_frame();
}

/// Reports the time until the first window, for the benchmark.
fn first_frame() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("REMEX_TIME").is_some() {
            CATransaction::flush();
            eprintln!("window after {:.1} ms", since_start().as_secs_f64() * 1000.0);
        }
    });
}

/// Time since the system started this process.
pub fn since_start() -> Duration {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let pid = std::process::id() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if read != size {
        return Duration::ZERO;
    }
    let start = Duration::from_secs(info.pbi_start_tvsec) + Duration::from_micros(info.pbi_start_tvusec);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    now.saturating_sub(start)
}

fn file_dialog(
    mtm: MainThreadMarker,
    parent: Option<Retained<NSWindow>>,
    dialog: FileDialog,
    done: PathsDone,
) {
    let (panel, open): (Retained<NSSavePanel>, _) = match &dialog {
        FileDialog::Open { folders, files, multiple, directory } => {
            let p = NSOpenPanel::openPanel(mtm);
            p.setCanChooseDirectories(*folders);
            p.setCanChooseFiles(*files);
            p.setAllowsMultipleSelection(*multiple);
            p.setShowsHiddenFiles(true);
            if let Some(d) = directory {
                p.setDirectoryURL(Some(&file_url(d)));
            }
            (p.clone().into_super(), Some(p))
        }
        FileDialog::Save { directory, name } => {
            let p = NSSavePanel::savePanel(mtm);
            p.setNameFieldStringValue(&NSString::from_str(name));
            p.setExtensionHidden(false);
            p.setCanCreateDirectories(true);
            if let Some(d) = directory {
                p.setDirectoryURL(Some(&file_url(d)));
            }
            (p, None)
        }
    };
    let done = Cell::new(Some(done));
    let result = panel.clone();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let mut paths = vec![];
        if response == NSModalResponseOK {
            let path = |u: &NSURL| u.path().map(|p| PathBuf::from(p.to_string()));
            match &open {
                Some(p) => paths.extend(p.URLs().iter().filter_map(|u| path(&u))),
                None => paths.extend(result.URL().and_then(|u| path(&u))),
            }
        }
        if let Some(done) = done.take() {
            later(move |s| done(&mut s.app, paths));
        }
    });
    match parent {
        Some(w) => panel.beginSheetModalForWindow_completionHandler(&w, &handler),
        None => panel.beginWithCompletionHandler(&handler),
    }
}

/// The first sentence or paragraph is the title of a dialog, whichever is
/// shorter.
fn split_title(text: &str) -> (&str, &str) {
    let first = text.split("\n\n").next().unwrap_or(text);
    let end = first.find(". ").map_or(first.len(), |i| i + 1);
    (&text[..end], text[end..].trim_start())
}

fn ask(mtm: MainThreadMarker, text: &str, buttons: &[String], done: ChoiceDone) {
    let alert = NSAlert::new(mtm);
    let (title, rest) = split_title(text);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(rest));
    for (i, b) in buttons.iter().enumerate() {
        let button = alert.addButtonWithTitle(&NSString::from_str(b));
        if i > 0 && i + 1 == buttons.len() {
            button.setKeyEquivalent(ns_string!("\u{1b}"));
        }
    }
    let last = buttons.len() - 1;
    let done = Cell::new(Some(done));
    let finish = move |response: NSModalResponse| {
        let choice = usize::try_from(response - NSAlertFirstButtonReturn).map_or(last, |i| i.min(last));
        if let Some(done) = done.take() {
            later(move |s| done(&mut s.app, choice));
        }
    };
    let parent = with(|s| {
        let id = s.app.active_window?;
        s.window(id).map(|w| w.ns.clone())
    });
    match parent.flatten().filter(|w| w.attachedSheet().is_none()) {
        Some(w) => alert.beginSheetModalForWindow_completionHandler(&w, Some(&RcBlock::new(finish))),
        None => finish(alert.runModal()),
    }
}

thread_local! {
    /// Who asked for a font, and whether one was chosen.
    static FONT: RefCell<Option<(FontDone, bool)>> = const { RefCell::new(None) };
}

fn choose_font(mtm: MainThreadMarker, name: &str, size: Option<f64>, done: FontDone) {
    let Some(delegate) = with(|s| s.delegate.clone()) else { return };
    font_closed();
    let size = size.unwrap_or(12.0);
    let font = NSFont::fontWithName_size(&NSString::from_str(name), size)
        .or_else(|| NSFont::userFixedPitchFontOfSize(size));
    let fonts = NSFontManager::sharedFontManager(mtm);
    if let Some(f) = &font {
        fonts.setSelectedFont_isMultiple(f, false);
    }
    // Safety: the delegate has a method for this and lives as long as the app.
    unsafe {
        fonts.setTarget(Some(&delegate));
        fonts.setAction(sel!(fontChosen:));
    }
    let Some(panel) = fonts.fontPanel(true) else { return };
    panel.setRestorable(false);
    // Safety: the same.
    unsafe {
        let center = NSNotificationCenter::defaultCenter();
        center.removeObserver_name_object(&delegate, Some(NSWindowWillCloseNotification), Some(&panel));
        center.addObserver_selector_name_object(
            &delegate,
            sel!(fontPanelClosed:),
            Some(NSWindowWillCloseNotification),
            Some(&panel),
        );
    }
    FONT.set(Some((done, false)));
    panel.makeKeyAndOrderFront(None);
}

/// Nobody waits for a font any more.
fn font_closed() {
    if let Some((done, false)) = FONT.take() {
        later(move |s| done(&mut s.app, None));
    }
}

// Delegate

define_class!(
    // Safety: NSObject may be subclassed, and there is no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RemexDelegate"]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            let quitting = with(|s| {
                if !s.quitting {
                    s.app.quit();
                }
                s.quitting
            });
            if quitting == Some(true) {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last(&self, _: &NSApplication) -> bool {
            false
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _: &NSApplication, visible: bool) -> bool {
            if !visible {
                later(|s| {
                    if s.app.windows.is_empty() {
                        s.app.new_window();
                    }
                });
            }
            true
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_state(&self, _: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _: &NSApplication, urls: &NSArray<NSURL>) {
            let paths: Vec<PathBuf> =
                urls.iter().filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect();
            later(move |s| s.open(&paths, false));
        }

        #[unsafe(method(applicationDidBecomeActive:))]
        fn active(&self, _: &NSNotification) {
            keys::read_custom();
            // Files may have changed where nobody watches.
            later(|s| {
                for v in s.app.views.keys().copied().collect::<Vec<_>>() {
                    if s.app.views.contains_key(&v) {
                        s.app.check_file(v);
                    }
                }
            });
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, w: &NSWindow) -> bool {
            on_window(w, |s, id| {
                s.app.run_in(Some(id), None, "close_window", &Value::Null);
            });
            false
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn became_key(&self, n: &NSNotification) {
            on_notification(n, |s, id| {
                s.app.window_focused(id, true);
                s.app.redraw = true;
            });
        }

        #[unsafe(method(windowDidResignKey:))]
        fn resigned_key(&self, n: &NSNotification) {
            on_notification(n, |s, id| {
                s.app.window_focused(id, false);
                s.app.redraw = true;
            });
        }

        #[unsafe(method(windowDidMove:))]
        fn moved(&self, n: &NSNotification) {
            on_notification(n, Shell::save_frame);
        }

        #[unsafe(method(windowDidResize:))]
        fn resized(&self, n: &NSNotification) {
            on_notification(n, Shell::save_frame);
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn occlusion(&self, n: &NSNotification) {
            on_notification(n, |s, id| s.window(id).into_iter().for_each(Win::seen));
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn entered_full_screen(&self, n: &NSNotification) {
            full_screen(n, true);
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn left_full_screen(&self, n: &NSNotification) {
            full_screen(n, false);
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            menubar::fill(menu, self);
        }
    }

    impl Delegate {
        #[unsafe(method(menuCommand:))]
        fn menu_command(&self, item: &NSMenuItem) {
            // Cmd+W closes the font dialog if that is in front.
            let fonts = NSFontManager::sharedFontManager(self.mtm()).fontPanel(false);
            if let Some(panel) = fonts.filter(|p| p.isKeyWindow()) {
                if item.keyEquivalent().to_string() == "w" {
                    panel.performClose(None);
                }
                return;
            }
            menubar::activate(item.tag());
        }

        #[unsafe(method(fontChosen:))]
        fn font_chosen(&self, fonts: &NSFontManager) {
            let start = fonts.selectedFont().unwrap_or_else(|| NSFont::systemFontOfSize(12.0));
            let font = fonts.convertFont(&start);
            fonts.setSelectedFont_isMultiple(&font, false);
            let name = font.familyName().unwrap_or_else(|| font.fontName()).to_string();
            let chosen = Some((name, font.pointSize()));
            let done = FONT.with_borrow_mut(|f| {
                let (done, any) = f.as_mut()?;
                *any = true;
                Some(done.clone())
            });
            if let Some(done) = done {
                later(move |s| done(&mut s.app, chosen));
            }
        }

        #[unsafe(method(fontPanelClosed:))]
        fn font_panel_closed(&self, _: &NSNotification) {
            font_closed();
        }

        #[unsafe(method(appearanceChanged:))]
        fn appearance_changed(&self, _: &NSNotification) {
            later(|s| {
                let dark = system_is_dark();
                if s.app.prefs.dark != dark {
                    s.app.prefs.dark = dark;
                    s.app.reload_settings();
                }
            });
        }
    }
);

impl Shell {
    /// Opens paths in the window in front, or in a new one.
    pub fn open(&mut self, paths: &[PathBuf], new_window: bool) {
        let front = self.app.active_window.filter(|w| self.app.window(*w).is_some());
        let window = match front {
            Some(w) if !new_window => w,
            _ => self.app.new_window(),
        };
        self.app.open_paths(window, paths, false);
        self.app.effects.push(Effect::BringToFront(self.app.active_window.unwrap_or(window)));
    }
}

fn on_window(ns: &NSWindow, f: impl FnOnce(&mut Shell, WindowId)) {
    with(|s| {
        let id = s.windows.iter().find(|w| std::ptr::eq(&raw const *w.ns, ns)).map(|w| w.id);
        if let Some(id) = id {
            f(s, id);
        }
    });
}

fn on_notification(n: &NSNotification, f: impl FnOnce(&mut Shell, WindowId)) {
    if let Some(w) = n.object().and_then(|o| o.downcast::<NSWindow>().ok()) {
        on_window(&w, f);
    }
}

/// Height of the title bar, and where the buttons in it end. Both are zero in
/// full screen.
fn title_bar(w: &NSWindow) -> (f32, f32) {
    if w.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return (0.0, 0.0);
    }
    let height = w.frame().size.height - w.contentLayoutRect().size.height;
    let end = w.standardWindowButton(NSWindowButton::ZoomButton).map_or(0.0, |b| {
        let r = b.convertRect_toView(b.bounds(), None);
        r.origin.x + r.size.width + 12.0
    });
    (height as f32, end as f32)
}

/// Does what the system settings say for a double click on a title bar.
pub fn title_bar_clicked_twice(w: &NSWindow) {
    let key = ns_string!("AppleActionOnDoubleClick");
    let action = NSUserDefaults::standardUserDefaults().stringForKey(key).map(|s| s.to_string());
    match action.as_deref() {
        Some("Minimize") => w.performMiniaturize(None),
        Some("None") => {}
        _ => w.performZoom(None),
    }
}

fn full_screen(n: &NSNotification, on: bool) {
    on_notification(n, |s, id| {
        if let Some(w) = s.app.window_mut(id) {
            w.full_screen = on;
        }
        s.app.redraw = true;
    });
}

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Delegate> {
        let this = Delegate::alloc(mtm).set_ivars(());
        let this: Retained<Delegate> = unsafe { msg_send![super(this), init] };
        let name = ns_string!("AppleInterfaceThemeChangedNotification");
        unsafe {
            NSDistributedNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &this,
                sel!(appearanceChanged:),
                Some(name),
                None,
            );
        }
        this
    }
}

#[cfg(test)]
mod tests {
    use super::split_title;

    #[test]
    fn titles_of_dialogs() {
        assert_eq!(split_title("Quit?"), ("Quit?", ""));
        assert_eq!(split_title("It is there. Remove it."), ("It is there.", "Remove it."));
        assert_eq!(
            split_title("Install “x” 1.0?\n\nFrom y. Not z.\n\nA. B"),
            ("Install “x” 1.0?", "From y. Not z.\n\nA. B")
        );
    }
}
