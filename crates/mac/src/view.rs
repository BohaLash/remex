//! The view that fills a window: gets events and shows the Metal layer.

use crate::keys;
use crate::shell::{self, Shell};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSCursor, NSDragOperation, NSDraggingContext, NSDraggingDestination, NSDraggingInfo, NSDraggingItem,
    NSDraggingSession, NSDraggingSource, NSEvent, NSEventModifierFlags, NSPasteboard, NSPasteboardType,
    NSPasteboardTypeFileURL, NSPasteboardTypeString, NSResponder, NSServicesMenuRequestor, NSTextInputClient,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSViewLayerContentsRedrawPolicy, NSWindow, NSWorkspace,
};
use objc2_core_graphics::CGColor;
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSObject, NSPoint, NSRange,
    NSRangePointer, NSRect, NSSize, NSString, NSURL,
};
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CADisplayLink, CALayer, CAMetalLayer, CATransaction};
use remex_editor::context::KeyResult;
use remex_editor::keymap::mods;
use remex_editor::{App, WindowId};
use remex_ui::{Blink, Button, Cursor, Instance, Ui};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

pub struct Ivars {
    window: WindowId,
    pub layer: Retained<CAMetalLayer>,
    pub link: RefCell<Option<Retained<CADisplayLink>>>,
    /// Holds the carets while they are not part of the picture.
    carets: RefCell<Option<Retained<CALayer>>>,
    /// A key that an input method got first and may give back.
    offered: RefCell<Option<Retained<NSEvent>>>,
    /// The next key press was tried as a shortcut already.
    swallow_key: Cell<bool>,
    /// The next shortcut was offered to the key map before the menus.
    tried: Cell<bool>,
    /// The icon of this file was pressed here, and may be dragged away.
    pressed_file: RefCell<Option<(PathBuf, (f32, f32))>>,
    /// The file that is dragged: where it was, and what finds it when moved.
    dragged_file: RefCell<Option<(PathBuf, Option<Retained<NSURL>>)>>,
}

define_class!(
    // Safety: NSView may be subclassed, and there is no `Drop`.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RemexView"]
    #[ivars = Ivars]
    pub struct RemexView;

    unsafe impl NSObjectProtocol for RemexView {}

    /// Methods of NSView and NSResponder.
    impl RemexView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        // Tabs in the title bar are dragged themselves. `press` moves the
        // window from the free places.
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            self.ivars().layer.clone().into_super()
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.fit_layer();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            self.fit_layer();
        }

        #[unsafe(method(displayLayer:))]
        fn display_layer(&self, _layer: &CALayer) {
            let id = self.ivars().window;
            shell::with(|s| s.draw_now(id, true));
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _link: &CADisplayLink) {
            let id = self.ivars().window;
            shell::with(|s| s.tick(id));
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            for a in self.trackingAreas() {
                self.removeTrackingArea(&a);
            }
            let options = NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::CursorUpdate
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    self.bounds(),
                    options,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _e: &NSEvent) {
            self.show_cursor();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.press(e, Button::Left);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, e: &NSEvent) {
            self.press(e, Button::Right);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, e: &NSEvent) {
            self.press(e, other_button(e));
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, e: &NSEvent) {
            self.release(e);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            if !self.drag_file(e) && !crate::tabs::dragged(e) {
                self.moved(e);
            }
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, e: &NSEvent) {
            self.moved(e);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            self.moved(e);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            self.ivars().pressed_file.take();
            if !crate::tabs::released(e) {
                self.release(e);
            }
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, e: &NSEvent) {
            self.release(e);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &NSEvent) {
            self.ui(|app, ui| ui.mouse_leave(app));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            let at = self.at(e);
            let (mut x, mut y) = (e.scrollingDeltaX() as f32, e.scrollingDeltaY() as f32);
            if !e.hasPreciseScrollingDeltas() {
                // Steps of a wheel count lines.
                (x, y) = (x * 18.0, y * 18.0);
            }
            if x != 0.0 || y != 0.0 {
                self.ui(|app, ui| ui.scroll(app, at, x, y, keys::modifiers(e.modifierFlags())));
            }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> Bool {
            (!self.ivars().tried.take() && self.shortcut(e)).into()
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, e: &NSEvent) {
            if !e.modifierFlags().contains(NSEventModifierFlags::Control) {
                let id = self.ivars().window;
                shell::with(|s| s.app.control_released(id));
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            NSCursor::setHiddenUntilMouseMoves(true);
            let p = keys::press(e);
            shell::with(|s| s.pressed = true);
            let tried = self.ivars().swallow_key.take();
            let shortcut = p.key.mods & (mods::SUPER | mods::CTRL) != 0;
            if self.is_composing() || !shortcut && self.has_input_method() {
                self.ivars().offered.replace(Some(objc2::Message::retain(e)));
                self.interpretKeyEvents(&NSArray::from_slice(&[e]));
                self.ivars().offered.take();
                return;
            }
            if !tried && self.key(&p) {
                return;
            }
            if !p.text.is_empty() {
                let id = self.ivars().window;
                shell::with(|s| s.app.type_text(id, &p.text));
            } else if !shortcut {
                // Dead keys start to compose a letter.
                self.interpretKeyEvents(&NSArray::from_slice(&[e]));
            }
        }

        /// The system asks this for each of its services.
        #[unsafe(method(validRequestorForSendType:returnType:))]
        fn valid_requestor(
            &self,
            send: Option<&NSPasteboardType>,
            back: Option<&NSPasteboardType>,
        ) -> *const AnyObject {
            let id = self.ivars().window;
            let fits = send.or(back).is_some()
                && send.is_none_or(is_text)
                && back.is_none_or(is_text)
                && shell::with(|s| {
                    (send.is_none() || s.app.can_share_selection(id))
                        && (back.is_none() || s.app.can_replace_selection(id))
                })
                .unwrap_or(false);
            if fits {
                return (self as *const Self).cast();
            }
            unsafe { msg_send![super(self), validRequestorForSendType: send, returnType: back] }
        }

        #[unsafe(method(cut:))]
        fn cut(&self, _: Option<&AnyObject>) {
            self.run("cut");
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _: Option<&AnyObject>) {
            self.run("copy");
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _: Option<&AnyObject>) {
            self.run("paste");
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _: Option<&AnyObject>) {
            self.run("select_all");
        }

        #[unsafe(method(undo:))]
        fn undo(&self, _: Option<&AnyObject>) {
            self.run("undo");
        }

        #[unsafe(method(redo:))]
        fn redo(&self, _: Option<&AnyObject>) {
            self.run("redo_or_repeat");
        }
    }

    unsafe impl NSTextInputClient for RemexView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &AnyObject, range: NSRange) {
            let (text, id) = (plain(text), self.ivars().window);
            let offered = self.ivars().offered.take();
            // A letter that an input method lets through may have a binding.
            if let Some(p) = offered.map(|e| keys::press(&e)).filter(|p| p.text == text)
                && !self.is_composing()
                && self.key(&p)
            {
                return;
            }
            shell::with(|s| {
                let Some(v) = s.app.window(id).and_then(|w| w.focused_view()) else { return };
                if s.app.composing(v).is_some() {
                    s.app.compose(v, "", 0..0);
                } else if range.location != NSNotFound as usize && range.length > 0 {
                    // The accent menu replaces the letter that was typed.
                    s.app.run("left_delete", &remex_config::Value::Null);
                }
                s.app.type_text(id, &text);
            });
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, _command: Sel) {
            if let Some(e) = self.ivars().offered.take() {
                self.key(&keys::press(&e));
            }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, text: &AnyObject, selected: NSRange, _range: NSRange) {
            let (text, id) = (plain(text), self.ivars().window);
            let byte = |units: usize| {
                let mut left = units;
                let take = |c: &char| {
                    let more = left > 0;
                    left = left.saturating_sub(c.len_utf16());
                    more
                };
                text.chars().take_while(take).map(char::len_utf8).sum::<usize>()
            };
            let range = byte(selected.location)..byte(selected.location + selected.length);
            shell::with(|s| {
                if let Some(v) = s.app.window(id).and_then(|w| w.focused_view()) {
                    s.app.compose(v, &text, range);
                }
            });
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            let id = self.ivars().window;
            shell::with(|s| {
                if let Some(v) = s.app.window(id).and_then(|w| w.focused_view()) {
                    s.app.end_composing(v);
                }
            });
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange::new(0, 0)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            if self.is_composing() { NSRange::new(0, 1) } else { NSRange::new(NSNotFound as usize, 0) }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            self.is_composing()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn substring(
            &self,
            _range: NSRange,
            _actual: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _range: NSRange, _actual: NSRangePointer) -> NSRect {
            let id = self.ivars().window;
            let find = |s: &mut Shell| {
                let w = s.windows.iter().find(|w| w.id == id)?;
                w.ui.caret_rect(&s.app)
            };
            let Some(r) = shell::with(find).flatten() else { return NSRect::ZERO };
            let size = NSSize::new(f64::from(r.w), f64::from(r.h));
            let r = NSRect::new(NSPoint::new(f64::from(r.x), f64::from(r.y)), size);
            let r = self.convertRect_toView(r, None);
            self.window().map_or(r, |w| w.convertRectToScreen(r))
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _at: NSPoint) -> usize {
            NSNotFound as usize
        }
    }

    unsafe impl NSServicesMenuRequestor for RemexView {
        #[unsafe(method(writeSelectionToPasteboard:types:))]
        fn write_selection(&self, board: &NSPasteboard, _types: &NSArray<NSPasteboardType>) -> Bool {
            let id = self.ivars().window;
            let Some(text) = shell::with(|s| s.app.shared_selection(id)).flatten() else { return Bool::NO };
            board.clearContents();
            board.setString_forType(&NSString::from_str(&text), unsafe { NSPasteboardTypeString }).into()
        }

        #[unsafe(method(readSelectionFromPasteboard:))]
        fn read_selection(&self, board: &NSPasteboard) -> Bool {
            let Some(text) = board.stringForType(unsafe { NSPasteboardTypeString }) else { return Bool::NO };
            let args = remex_config::map! { "text" => text.to_string() }.into();
            let id = self.ivars().window;
            shell::with(|s| {
                let writable = s.app.can_replace_selection(id);
                if writable {
                    s.app.run_in(Some(id), None, "paste_text", &args);
                }
                writable
            })
            .unwrap_or(false)
            .into()
        }
    }

    unsafe impl NSDraggingDestination for RemexView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            // The file of this window is here already.
            let own =
                info.draggingSource().is_some_and(|s| std::ptr::eq(&raw const *s, (&raw const *self).cast()));
            if own { NSDragOperation::None } else { NSDragOperation::Copy }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let p = self.convertPoint_fromView(info.draggingLocation(), None);
            let at = (p.x as f32, p.y as f32);
            let mut paths: Vec<PathBuf> = vec![];
            for item in info.draggingPasteboard().pasteboardItems().iter().flatten() {
                let text = item.stringForType(unsafe { NSPasteboardTypeFileURL });
                let path = text.and_then(|t| NSURL::URLWithString(&t)).and_then(|u| u.path());
                paths.extend(path.map(|p| PathBuf::from(p.to_string())));
            }
            let id = self.ivars().window;
            shell::with(|s| {
                let on_side_bar = s.windows.iter().any(|w| w.id == id && w.ui.is_side_bar(at));
                s.app.open_paths(id, &paths, on_side_bar);
            });
            true
        }
    }

    unsafe impl NSDraggingSource for RemexView {
        /// Others get a copy. Only with the command key they may take the file.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn drag_operations(&self, _s: &NSDraggingSession, _c: NSDraggingContext) -> NSDragOperation {
            match NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Command) {
                true => NSDragOperation::Move | NSDragOperation::Generic,
                false => NSDragOperation::Copy,
            }
        }

        #[unsafe(method(ignoreModifierKeysForDraggingSession:))]
        fn ignores_modifiers(&self, _s: &NSDraggingSession) -> bool {
            true
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn drag_ended(&self, _s: &NSDraggingSession, _at: NSPoint, done: NSDragOperation) {
            let Some((old, Some(url))) = self.ivars().dragged_file.take() else { return };
            if done.intersects(NSDragOperation::Move | NSDragOperation::Generic) {
                shell::later(move |s| follow(&mut s.app, old, url, 10));
            }
        }
    }
);

/// The path of a file that is known by its number.
fn place_of(url: &NSURL) -> Option<PathBuf> {
    url.filePathURL().and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
}

/// Finds out where a dragged file is now, which may take the other app a while.
fn follow(app: &mut App, old: PathBuf, url: Retained<NSURL>, tries: usize) {
    match place_of(&url).filter(|n| *n != old && !old.exists() && n.exists()) {
        Some(new) => app.follow_file(&old, &new),
        None if tries > 0 => {
            app.after(std::time::Duration::from_millis(300), move |app| follow(app, old, url, tries - 1));
        }
        None => {}
    }
}

/// Input methods pass plain strings or ones with attributes.
fn plain(text: &AnyObject) -> String {
    if let Some(s) = text.downcast_ref::<NSAttributedString>() {
        return s.string().to_string();
    }
    text.downcast_ref::<NSString>().map_or(String::new(), |s| s.to_string())
}

/// Is this a window with text to edit, and not a dialog of the system?
pub fn is_editor(w: &NSWindow) -> bool {
    of_window(w).is_some()
}

pub fn of_window(w: &NSWindow) -> Option<Retained<RemexView>> {
    w.contentView()?.downcast().ok()
}

impl RemexView {
    pub fn new(mtm: MainThreadMarker, window: WindowId, frame: NSRect) -> Retained<RemexView> {
        let layer = CAMetalLayer::new();
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setOpaque(true);
        let srgb = unsafe { objc2_core_graphics::kCGColorSpaceSRGB };
        layer.setColorspace(objc2_core_graphics::CGColorSpace::with_name(Some(srgb)).as_deref());
        let ivars = Ivars {
            window,
            layer,
            link: RefCell::default(),
            carets: RefCell::default(),
            offered: RefCell::default(),
            swallow_key: Cell::new(false),
            tried: Cell::new(false),
            pressed_file: RefCell::default(),
            dragged_file: RefCell::default(),
        };
        let this = RemexView::alloc(mtm).set_ivars(ivars);
        let this: Retained<RemexView> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::DuringViewResize);
        this.setWantsLayer(true);
        unsafe { this.registerForDraggedTypes(&NSArray::from_slice(&[NSPasteboardTypeFileURL])) };
        if this.respondsToSelector(sel!(displayLinkWithTarget:selector:)) {
            let link = unsafe { this.displayLinkWithTarget_selector(&this, sel!(tick:)) };
            link.setPaused(true);
            unsafe {
                let modes = objc2_foundation::NSRunLoopCommonModes;
                link.addToRunLoop_forMode(&objc2_foundation::NSRunLoop::mainRunLoop(), modes);
            }
            this.ivars().link.replace(Some(link));
        }
        this
    }

    /// Gives the layer its size in pixels. A layer drops the images that it
    /// keeps for the next frames when its size changes, and goes on to show
    /// the last one. So one row less frees them.
    pub fn size_images(&self, drop: bool) {
        let Some(w) = self.window() else { return };
        let (scale, size) = (w.backingScaleFactor(), self.bounds().size);
        let less = if drop { 1.0 } else { 0.0 };
        let (width, height) = ((size.width * scale).round(), (size.height * scale).round() - less);
        self.ivars().layer.setDrawableSize(NSSize::new(width, height.max(1.0)));
    }

    /// Shows carets above the picture. The window server can let them blink,
    /// so that no frame is drawn while nothing else happens.
    pub fn lift_carets(&self, carets: &[Instance], scale: f32) {
        let all = CALayer::new();
        for c in carets {
            let one = CALayer::new();
            let [x, y, w, h] = c.rect.map(|v| f64::from(v / scale));
            one.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
            let [r, g, b, a] = c.color.map(f64::from);
            one.setBackgroundColor(Some(&CGColor::new_srgb(r, g, b, a)));
            all.addSublayer(&one);
        }
        self.ivars().layer.addSublayer(&all);
        self.ivars().carets.replace(Some(all));
    }

    pub fn blink(&self, b: &Blink) {
        let opacity = if b.visible { 1.0 } else { 0.0 };
        if let Some(l) = self.ivars().carets.borrow().as_ref().filter(|l| l.opacity() != opacity) {
            CATransaction::begin();
            CATransaction::setAnimationDuration(b.fade.as_secs_f64());
            l.setOpacity(opacity);
            CATransaction::commit();
        }
    }

    pub fn has_lifted_carets(&self) -> bool {
        self.ivars().carets.borrow().is_some()
    }

    /// The picture has carets again.
    pub fn drop_carets(&self) {
        if let Some(l) = self.ivars().carets.take() {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            l.removeFromSuperlayer();
            CATransaction::commit();
        }
    }

    pub fn fit_layer(&self) {
        let Some(w) = self.window() else { return };
        let (scale, size) = (w.backingScaleFactor(), self.bounds().size);
        let layer = &self.ivars().layer;
        layer.setContentsScale(scale);
        self.size_images(false);
        let id = self.ivars().window;
        shell::with(|s| s.resized(id, (size.width as f32, size.height as f32), scale as f32));
    }

    fn at(&self, e: &NSEvent) -> (f32, f32) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        (p.x as f32, p.y as f32)
    }

    fn ui(&self, f: impl FnOnce(&mut App, &mut Ui)) {
        let id = self.ivars().window;
        shell::with(|s| {
            if let Some(w) = s.windows.iter_mut().find(|w| w.id == id) {
                f(&mut s.app, &mut w.ui);
            }
        });
    }

    fn press(&self, e: &NSEvent, button: Button) {
        let (at, clicks) = (self.at(e), e.clickCount().max(1) as usize);
        let held = keys::modifiers(e.modifierFlags());
        let (mut title, mut plain) = (false, false);
        self.ui(|app, ui| {
            let file = ui.file_at(at).filter(|_| button == Button::Left);
            self.ivars().pressed_file.replace(file.map(|f| (f, at)));
            (title, plain) = (ui.is_title_bar(at), ui.is_plain_title_bar(at));
            ui.mouse_down(app, at, button, clicks, held);
        });
        crate::tabs::pressed(self.ivars().window);
        let Some(w) = self.window().filter(|_| title && button == Button::Left && held & mods::CTRL == 0)
        else {
            return;
        };
        match clicks {
            1 => w.performWindowDragWithEvent(e),
            2 if plain => shell::title_bar_clicked_twice(&w),
            _ => {}
        }
    }

    /// Hands the file to the system once its icon was pulled a little. Tells
    /// whether the mouse belongs to the icon.
    fn drag_file(&self, e: &NSEvent) -> bool {
        let Some((file, from)) = self.ivars().pressed_file.borrow().clone() else { return false };
        let at = self.at(e);
        if (at.0 - from.0).hypot(at.1 - from.1) < 3.0 {
            return true;
        }
        self.ivars().pressed_file.take();
        // The system keeps the end of the drag for itself.
        self.ui(|app, ui| ui.mouse_up(app, from, false));
        let path = NSString::from_str(&file.to_string_lossy());
        let url = NSURL::fileURLWithPath(&path);
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&path);
        let place = NSRect::new(
            NSPoint::new(f64::from(at.0) - 16.0, f64::from(at.1) - 16.0),
            NSSize::new(32.0, 32.0),
        );
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*url),
        );
        unsafe { item.setDraggingFrame_contents(place, Some(&icon)) };
        self.ivars().dragged_file.replace(Some((file, url.fileReferenceURL())));
        let items = NSArray::from_retained_slice(&[item]);
        self.beginDraggingSessionWithItems_event_source(&items, e, ProtocolObject::from_ref(self));
        true
    }

    fn moved(&self, e: &NSEvent) {
        let at = self.at(e);
        self.ui(|app, ui| ui.mouse_move(app, at));
        self.show_cursor();
    }

    fn release(&self, e: &NSEvent) {
        let at = self.at(e);
        let copy = e.modifierFlags().contains(NSEventModifierFlags::Option);
        self.ui(|app, ui| ui.mouse_up(app, at, copy));
    }

    fn show_cursor(&self) {
        let mut shape = Cursor::Arrow;
        self.ui(|_, ui| shape = ui.cursor());
        #[allow(deprecated)]
        let c = match shape {
            Cursor::Arrow => NSCursor::arrowCursor(),
            Cursor::Text => NSCursor::IBeamCursor(),
            Cursor::Hand => NSCursor::pointingHandCursor(),
            Cursor::ResizeH => NSCursor::resizeLeftRightCursor(),
            Cursor::ResizeV => NSCursor::resizeUpDownCursor(),
        };
        c.set();
    }

    fn shortcut(&self, e: &NSEvent) -> bool {
        let key_window = self.window().is_some_and(|w| w.isKeyWindow());
        let p = keys::press(e);
        if !key_window || p.key.mods & (mods::SUPER | mods::CTRL) == 0 || self.is_composing() {
            return false;
        }
        shell::with(|s| s.pressed = true);
        let done = self.key(&p);
        // The same event comes again as a normal key press.
        self.ivars().swallow_key.set(!done && p.key.mods & mods::SUPER == 0);
        done
    }

    /// Runs a shortcut before the system looks for it in the menus. Returns
    /// whether there was one.
    pub fn shortcut_first(&self, e: &NSEvent) -> bool {
        // The system arranges windows with the globe key. What it does not use
        // comes back as a normal key press.
        let last = keys::may_have_globe(e);
        let done = !last && keys::is_for_key_map(e) && self.shortcut(e);
        self.ivars().tried.set(last || !done && keys::is_for_key_map(e));
        done
    }

    /// The next shortcut is for the menus first, and for the key map only if
    /// they do not have it.
    pub fn leave_to_system(&self) {
        self.ivars().tried.set(true);
    }

    fn key(&self, p: &remex_editor::context::KeyPress) -> bool {
        let id = self.ivars().window;
        shell::with(|s| s.app.key_press(id, p) == KeyResult::Handled).unwrap_or(false)
    }

    fn run(&self, command: &str) {
        let id = self.ivars().window;
        shell::with(|s| s.app.run_in(Some(id), None, command, &remex_config::Value::Null));
    }

    fn is_composing(&self) -> bool {
        let id = self.ivars().window;
        let find = |s: &mut Shell| s.app.composing(s.app.window(id)?.focused_view()?);
        shell::with(find).flatten().is_some()
    }

    /// Does the keyboard go through an input method, as for Japanese?
    fn has_input_method(&self) -> bool {
        let source = self.inputContext().and_then(|c| c.selectedKeyboardInputSource());
        source.is_some_and(|s| s.to_string().starts_with("com.apple.inputmethod"))
    }
}

/// Is this the type of plain text, by its name of today or its first one?
fn is_text(kind: &NSPasteboardType) -> bool {
    let kind = kind.to_string();
    kind == "public.utf8-plain-text" || kind == "public.plain-text" || kind == "NSStringPboardType"
}

/// The third button and those after it.
fn other_button(e: &NSEvent) -> Button {
    match e.buttonNumber() {
        3 => Button::Back,
        4 => Button::Forward,
        _ => Button::Middle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_files_are_found() {
        let dir = std::env::temp_dir().join(format!("remex-moved-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("to")).unwrap();
        let (old, new) = (dir.join("a b.txt"), dir.join("to/c.txt"));
        std::fs::write(&old, "text").unwrap();
        let url = NSURL::fileURLWithPath(&NSString::from_str(&old.to_string_lossy()));
        let url = url.fileReferenceURL().unwrap();
        std::fs::rename(&old, &new).unwrap();
        let found = place_of(&url).unwrap();
        assert_eq!(found.canonicalize().unwrap(), new.canonicalize().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
