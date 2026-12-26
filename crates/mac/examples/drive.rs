//! Checks the whole way of input: posts native events to a real window and
//! looks at what the editor made of them. Needs a screen.

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::runtime::Bool;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventModifierFlags as Flags, NSEventType, NSPasteboard,
        NSPasteboardNameDrag, NSPasteboardTypeFileURL, NSPasteboardTypeString,
    };
    use objc2_core_graphics::{CGEvent, CGEventFlags};
    use objc2_foundation::{
        NSArgumentDomain, NSArray, NSDictionary, NSPoint, NSString, NSURL, NSUserDefaults, ns_string,
    };
    use remex_editor::app::Handle;
    use remex_editor::prefs::{Bundle, Paths};
    use remex_editor::{App, preload};
    use std::path::Path;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    /// Posts a key as the keyboard would.
    fn key(text: &str, plain: &str, code: u16, flags: Flags) {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let Some(w) = app.keyWindow() else { panic!("no window has the keyboard") };
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::ZERO,
                flags,
                0.0,
                w.windowNumber(),
                None,
                &NSString::from_str(text),
                &NSString::from_str(plain),
                false,
                code,
            );
            app.postEvent_atStart(&e.unwrap(), false);
        }
    }

    fn click(x: f64, y: f64, clicks: isize, flags: Flags) {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let w = app.keyWindow().unwrap();
        let height = w.contentView().unwrap().bounds().size.height;
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                NSPoint::new(x, height - y),
                flags,
                0.0,
                w.windowNumber(),
                None,
                0,
                clicks,
                1.0,
            );
            app.postEvent_atStart(&e.unwrap(), false);
        }
    }

    struct Driver(Handle);

    impl Driver {
        fn get<T: Send + 'static>(&self, f: impl FnOnce(&mut App) -> T + Send + 'static) -> T {
            let (tx, rx) = channel();
            self.0.post(move |app| drop(tx.send(f(app))));
            rx.recv_timeout(Duration::from_secs(5)).expect("the editor answers")
        }

        /// Does something on the main thread, and waits until it had effect.
        fn act(&self, f: impl FnOnce() + Send + 'static) {
            self.get(|_| f());
            std::thread::sleep(Duration::from_millis(60));
        }

        fn shown(&self) -> String {
            self.get(|app| {
                let Some(v) = app.focused_view() else { return "no view".into() };
                let mut text = app.text(v);
                for r in app.view(v).selection.iter().rev() {
                    text.insert(r.end(), if r.is_empty() { '|' } else { '»' });
                    if !r.is_empty() {
                        text.insert(r.begin(), '«');
                    }
                }
                text
            })
        }

        fn expect(&self, what: &str, text: &str) {
            let shown = self.shown();
            let ok = shown == text;
            println!(
                "{} {what}{}",
                if ok { "ok  " } else { "FAIL" },
                if ok { String::new() } else { format!(": {shown:?} instead of {text:?}") }
            );
        }
    }

    /// Pulls the icon of the file, and looks what other apps would get.
    fn drag_icon(d: &Driver) {
        let file = std::env::temp_dir().join(format!("remex dräg-{}.txt", std::process::id()));
        std::fs::write(&file, "text").unwrap();
        let path = file.canonicalize().unwrap();
        let open = path.clone();
        d.act(move || {
            NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag }).clearContents();
            // The drag ends where the pointer really is. This window does not
            // take its own file, and so no other app gets it.
            let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
            let (w, at) = (app.keyWindow().unwrap(), NSEvent::mouseLocation());
            let size = w.frame().size;
            w.setFrameOrigin(NSPoint::new(at.x - size.width / 2.0, at.y - size.height / 2.0));
        });
        d.get(move |app| app.open_file(app.windows[0].id, &open, Default::default()));
        std::thread::sleep(Duration::from_millis(500));
        d.act(|| {
            let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
            let (r, at) = (app.keyWindow().unwrap().frame(), NSEvent::mouseLocation());
            let inside = (r.origin.x..r.origin.x + r.size.width).contains(&at.x)
                && (r.origin.y..r.origin.y + r.size.height).contains(&at.y);
            assert!(inside, "the pointer has left the window");
            mouse(NSEventType::LeftMouseUp, 100.0, 40.0);
            mouse(NSEventType::LeftMouseDragged, 100.0, 40.0);
            mouse(NSEventType::LeftMouseDown, 96.0, 14.0);
        });
        std::thread::sleep(Duration::from_millis(500));
        let (tx, rx) = channel();
        d.act(move || {
            let board = NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag });
            let url = board.stringForType(unsafe { NSPasteboardTypeFileURL });
            let url = url.and_then(|t| NSURL::URLWithString(&t)).and_then(|u| u.path());
            tx.send(url.map(|p| p.to_string())).unwrap();
        });
        let got = rx.recv().unwrap();
        let ok = got.as_ref().is_some_and(|g| Path::new(g).canonicalize().is_ok_and(|g| g == path));
        println!("{} dragging the icon of the file: {got:?}", if ok { "ok  " } else { "FAIL" });
        // The drag has taken the first release, and waits for one more.
        d.act(|| mouse(NSEventType::LeftMouseUp, 100.0, 40.0));
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_file(&file);
    }

    fn mouse(kind: NSEventType, x: f64, y: f64) {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let w = app.keyWindow().unwrap();
        let height = w.contentView().unwrap().bounds().size.height;
        let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            NSPoint::new(x, height - y),
            Flags::empty(),
            0.0,
            w.windowNumber(),
            None,
            0,
            1,
            1.0,
        );
        app.postEvent_atStart(&e.unwrap(), true);
    }

    /// Sends control and globe with a key. The system only takes real events.
    fn globe_key(code: u16) {
        for down in [true, false] {
            let e = CGEvent::new_keyboard_event(None, code, down).unwrap();
            CGEvent::set_flags(Some(&e), CGEventFlags::MaskControl | CGEventFlags::MaskSecondaryFn);
            CGEvent::post_to_pid(std::process::id() as i32, Some(&e));
        }
    }

    /// Gives menu items other keys, as the system's settings do, for this run.
    fn give_custom_keys() {
        let names = ["Upper Case", "Lower Case", "Title Case", "Swap Case"].map(NSString::from_str);
        let keys = ["@~^u", "\u{F708}", "~$j", "@d"].map(NSString::from_str);
        let keys = NSDictionary::from_retained_objects(&names.each_ref().map(|n| &**n), &keys);
        let all = NSDictionary::from_slices(&[ns_string!("NSUserKeyEquivalents")], &[keys.as_ref()]);
        unsafe { NSUserDefaults::standardUserDefaults().setVolatileDomain_forName(&all, NSArgumentDomain) };
    }

    /// The size of the front window, and whether all are in the Dock.
    fn front(d: &Driver) -> (f64, f64, bool) {
        d.get(|_| {
            let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
            let size = app.keyWindow().map_or((0.0, 0.0), |w| (w.frame().size.width, w.frame().size.height));
            (size.0, size.1, app.windows().iter().any(|w| w.isMiniaturized()))
        })
    }

    /// Shortcuts that belong to the user or the system come before key maps.
    fn system_keys(d: &Driver) {
        let check = |what: &str, ok: bool, seen: &dyn std::fmt::Debug| {
            println!("{} {what}: {seen:?}", if ok { "ok  " } else { "FAIL" });
        };
        let own = Flags::Command | Flags::Control | Flags::Option;
        d.act(|| key("a", "a", 0, Flags::Command));
        d.act(move || key("\u{15}", "u", 32, own));
        d.expect("a custom key", "«AB C»");
        d.act(|| key("\u{F708}", "\u{F708}", 96, Flags::Function));
        d.expect("a custom function key", "«ab c»");
        d.act(|| key("Ô", "J", 38, Flags::Option | Flags::Shift));
        d.expect("a custom key that would type", "«Ab C»");
        d.act(|| key("d", "d", 2, Flags::Command));
        d.expect("a custom key that a key map has, too", "«aB c»");
        d.act(move || key("\u{13}", "г", 32, own));
        d.expect("a custom key in another alphabet", "«AB C»");
        for _ in 0..5 {
            d.act(|| key("z", "z", 6, Flags::Command));
        }
        d.expect("undo of all these", "«ab c»");
        let wait = || std::thread::sleep(Duration::from_millis(1000));
        let before = front(d);
        d.act(|| globe_key(3));
        wait();
        let after = front(d);
        check("globe+ctrl+f fills the screen", after.0 > before.0 && after.1 > before.1, &(before, after));
        d.act(|| globe_key(15));
        wait();
        check("globe+ctrl+r brings the size back", front(d).0 < after.0, &front(d));
        d.expect("these keys do not reach the text", "«ab c»");
        let arrow = Flags::Control | Flags::Function | Flags::NumericPad;
        d.act(move || key("\u{F702}", "\u{F702}", 123, arrow));
        d.expect("control with an arrow", "ab |c");
        d.act(|| key("a", "a", 0, Flags::Command));
        d.act(|| key("m", "m", 46, Flags::Command));
        wait();
        check("cmd+m", front(d).2, &front(d));
        d.act(|| {
            let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
            for w in app.windows().iter().filter(|w| w.isMiniaturized()) {
                w.makeKeyAndOrderFront(None);
            }
        });
        wait();
    }

    /// Asks the view for text and gives it other text, as a service does.
    fn services(d: &Driver) {
        d.act(|| key("a", "a", 0, Flags::Command));
        let (tx, rx) = channel();
        // Not while the editor does something, as `get` would.
        dispatch2::DispatchQueue::main().exec_async(move || {
            let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
            let view = app.keyWindow().and_then(|w| w.firstResponder()).unwrap();
            let text = unsafe { NSPasteboardTypeString };
            let picture = ns_string!("public.tiff");
            let takes = |kind| view.validRequestorForSendType_returnType(Some(text), Some(kind)).is_some();
            let takes = (takes(text), takes(picture));
            let board = NSPasteboard::pasteboardWithUniqueName();
            let types = NSArray::from_slice(&[text]);
            let _: Bool = unsafe { msg_send![&*view, writeSelectionToPasteboard: &*board, types: &*types] };
            let got = board.stringForType(text).map(|s| s.to_string());
            board.clearContents();
            board.setString_forType(ns_string!("new"), text);
            let _: Bool = unsafe { msg_send![&*view, readSelectionFromPasteboard: &*board] };
            tx.send((takes.0, takes.1, got, app.servicesMenu().is_some())).unwrap();
        });
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("the view answers");
        let ok = got == (true, false, Some("ab c".into()), true);
        println!("{} services get the selection: {got:?}", if ok { "ok  " } else { "FAIL" });
        d.expect("services replace the selection", "new|");
        d.act(|| key("z", "z", 6, Flags::Command));
        d.expect("undo of a service", "«ab c»");
    }

    fn script(d: &Driver) {
        while d.get(|app| app.focused_view().is_none() && app.windows.is_empty()) {}
        std::thread::sleep(Duration::from_millis(500));
        let none = Flags::empty();
        for (c, code) in [("a", 0), ("b", 11), (" ", 49), ("c", 8)] {
            d.act(move || key(c, c, code, none));
        }
        d.expect("typing", "ab c|");
        d.act(move || key("(", "(", 25, Flags::Shift));
        d.expect("brackets are closed", "ab c(|)");
        d.act(move || key("\u{7f}", "\u{7f}", 51, none));
        d.expect("backspace", "ab c|");
        d.act(move || key("\u{F702}", "\u{F702}", 123, Flags::Option | Flags::Function | Flags::NumericPad));
        d.expect("option with an arrow", "ab |c");
        d.act(|| key("a", "a", 0, Flags::Command));
        d.expect("command with a letter", "«ab c»");
        d.act(move || key("\u{F703}", "\u{F703}", 124, Flags::Function | Flags::NumericPad));
        d.act(move || key("\u{F702}", "\u{F702}", 123, Flags::Shift | Flags::Function | Flags::NumericPad));
        d.act(move || key("d", "d", 2, none));
        d.expect("typing over a selection", "ab d|");
        d.act(|| key("z", "z", 6, Flags::Command));
        d.expect("undo", "ab «c»");
        d.act(|| key("\u{1}", "a", 0, Flags::Control));
        d.expect("control with a letter", "|ab c");
        d.act(|| key("a", "a", 0, Flags::Command));
        d.act(|| key("k", "k", 40, Flags::Command));
        d.act(|| key("u", "u", 32, Flags::Command));
        d.expect("two shortcuts in a row", "«AB C»");
        d.act(|| key("z", "z", 6, Flags::Command));
        d.act(|| key("9", "9", 25, Flags::Command | Flags::Control | Flags::Option));
        d.expect("a shortcut without a meaning", "«ab c»");
        system_keys(d);
        services(d);
        let tabs = || d.get(|app| app.windows[0].groups[0].tabs.len());
        let before = tabs();
        d.act(|| key("n", "n", 45, Flags::Command));
        println!("{} one new tab", if tabs() == before + 1 { "ok  " } else { "FAIL" });
        d.act(|| key("w", "w", 13, Flags::Command));
        println!("{} close tab", if tabs() == before { "ok  " } else { "FAIL" });
        d.act(move || click(120.0, 40.0, 2, none));
        d.expect("double click", "ab «c»");
        d.act(move || click(120.0, 40.0, 1, Flags::Control | Flags::Shift));
        d.expect("a click that a mouse map wants", "ab «C»");
        d.act(|| key("z", "z", 6, Flags::Command));
        d.act(|| key("P", "p", 35, Flags::Command | Flags::Shift));
        let open = d.get(|app| app.windows[0].overlay.is_some());
        println!("{} command palette", if open { "ok  " } else { "FAIL" });
        d.act(move || key("\u{1b}", "\u{1b}", 53, none));
        let open = d.get(|app| app.windows[0].overlay.is_some());
        println!("{} escape", if open { "FAIL" } else { "ok  " });
        d.act(|| key("a", "a", 0, Flags::Command));
        let begin = Instant::now();
        for _ in 0..200 {
            d.get(move |_| key("x", "x", 7, none));
        }
        let typed = || d.get(|app| app.focused_view().map_or(0, |v| app.buffer(v).rope.len()));
        while typed() < 200 && begin.elapsed() < Duration::from_secs(5) {}
        println!("{} 200 letters in {:?}", if typed() == 200 { "ok  " } else { "FAIL" }, begin.elapsed());
        d.act(|| key("n", "n", 45, Flags::Command | Flags::Shift));
        println!("{} new window", if d.get(|app| app.windows.len()) == 2 { "ok  " } else { "FAIL" });
        d.act(|| key("w", "w", 13, Flags::Command | Flags::Shift));
        std::thread::sleep(Duration::from_millis(200));
        println!("{} close window", if d.get(|app| app.windows.len()) == 1 { "ok  " } else { "FAIL" });
        drag_icon(d);
        // The editor asks before it closes unsaved text, or keeps it.
        d.act(|| key("q", "q", 12, Flags::Command));
        std::thread::sleep(Duration::from_millis(1500));
        println!("FAIL quit");
        std::process::exit(1);
    }

    pub fn main() {
        let home = std::env::temp_dir().join(format!("remex-drive-{}", std::process::id()));
        let packages = home.join("Packages");
        std::fs::create_dir_all(packages.join("User")).unwrap();
        let clicks = r#"[{"button": "button1", "modifiers": ["ctrl", "shift"],
            "press_command": "drag_select", "press_args": {"by": "words"}, "command": "upper_case"}]"#;
        std::fs::write(packages.join("User/Default.sublime-mousemap"), clicks).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        for dir in ["vendor", "core"] {
            for e in std::fs::read_dir(root.join(dir)).unwrap().flatten().filter(|e| e.path().is_dir()) {
                std::os::unix::fs::symlink(e.path().canonicalize().unwrap(), packages.join(e.file_name()))
                    .unwrap();
            }
        }
        give_custom_keys();
        remex_mac::run(remex_mac::Options {
            preloaded: preload::start(Paths { root: home }, Bundle::default, vec![], false),
            open: Box::new(|app| {
                app.new_file(app.windows[0].id);
            }),
            plugins: Box::new(|app| {
                let d = Driver(app.handle());
                std::thread::spawn(move || script(&d));
            }),
        });
    }
}
