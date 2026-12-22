//! The menu bar and context menus.

use crate::keys;
use crate::shell::{self, Delegate, with};
use crate::view::RemexView;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject, Sel};
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSEventType, NSMenu,
    NSMenuItem,
};
use objc2_foundation::{NSPoint, NSString, ns_string};
use remex_editor::WindowId;
use remex_ui::menu::{self, MenuItem};
use std::cell::{Cell, RefCell};

thread_local! {
    static MAIN: RefCell<Vec<MenuItem>> = const { RefCell::new(vec![]) };
    static STALE: Cell<bool> = const { Cell::new(true) };
    /// Commands of the items that were created, by their tag.
    static ITEMS: RefCell<Vec<(Option<WindowId>, MenuItem)>> = const { RefCell::new(vec![]) };
}

/// The next menu that opens is read again.
pub fn changed() {
    STALE.set(true);
}

const TITLES: [&str; 11] =
    ["Remex", "File", "Edit", "Selection", "Find", "View", "Goto", "Tools", "Project", "Window", "Help"];

/// Creates the bar with empty menus, which are filled when they are needed.
/// Only the first has keys that are not in any key map, such as cmd+q.
pub fn install(mtm: MainThreadMarker, delegate: &Delegate) {
    let bar = NSMenu::new(mtm);
    for title in TITLES {
        let title = NSString::from_str(title);
        let item = NSMenuItem::new(mtm);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(delegate)));
        if title.to_string() == TITLES[0] {
            application_menu(mtm, &menu, delegate);
        }
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        if title.to_string() == "Window" {
            NSApplication::sharedApplication(mtm).setWindowsMenu(Some(&menu));
        }
    }
    NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
}

fn load() {
    if STALE.replace(false) {
        ITEMS.with(|i| i.borrow_mut().retain(|x| x.0.is_some()));
    }
    // Check marks may have changed at any time.
    if let Some(m) = with(|s| menu::load(&mut s.app, "Main")) {
        MAIN.with(|x| x.replace(m));
    }
}

/// For most keys the system looks for a menu item first, and has all menus
/// filled for that, which takes longer than anything else a key does.
/// Editor windows know their keys without menus.
fn only_looks_for_key(mtm: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    app.currentEvent().is_some_and(|e| e.r#type() == NSEventType::KeyDown)
        && app.keyWindow().and_then(|w| w.contentView()).is_some_and(|v| v.isKindOfClass(RemexView::class()))
}

pub fn fill(menu: &NSMenu, delegate: &Delegate) {
    let mtm = delegate.mtm();
    let title = menu.title().to_string();
    if only_looks_for_key(mtm) {
        return;
    }
    load();
    menu.removeAllItems();
    if title == "Remex" {
        return application_menu(mtm, menu, delegate);
    }
    let items = MAIN.with(|m| m.borrow().iter().find(|m| m.caption == title).map(|m| m.children.clone()));
    for i in items.unwrap_or_default() {
        menu.addItem(&build(mtm, None, &i, delegate));
    }
}

fn plain(mtm: MainThreadMarker, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    }
}

fn application_menu(mtm: MainThreadMarker, menu: &NSMenu, delegate: &Delegate) {
    let line = || menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&plain(mtm, "About Remex", sel!(orderFrontStandardAboutPanel:), ""));
    line();
    let settings = MAIN.with(|m| m.borrow().iter().find(|m| m.id == "preferences").cloned());
    if let Some(mut s) = settings {
        s.caption = "Settings".into();
        menu.addItem(&build(mtm, None, &s, delegate));
        line();
    }
    menu.addItem(&plain(mtm, "Hide Remex", sel!(hide:), "h"));
    let others = plain(mtm, "Hide Others", sel!(hideOtherApplications:), "h");
    others.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    menu.addItem(&others);
    menu.addItem(&plain(mtm, "Show All", sel!(unhideAllApplications:), ""));
    line();
    menu.addItem(&plain(mtm, "Quit Remex", sel!(terminate:), "q"));
}

/// Text fields of the system use the same menu for their own editing.
fn shared_action(m: &MenuItem) -> Option<Sel> {
    Some(match m.command.as_str() {
        "cut" => sel!(cut:),
        "copy" => sel!(copy:),
        "paste" => sel!(paste:),
        "undo" => sel!(undo:),
        "redo_or_repeat" => sel!(redo:),
        "select_all" => sel!(selectAll:),
        _ => return None,
    })
}

fn build(
    mtm: MainThreadMarker,
    window: Option<WindowId>,
    m: &MenuItem,
    delegate: &Delegate,
) -> Retained<NSMenuItem> {
    if m.separator {
        return NSMenuItem::separatorItem(mtm);
    }
    let shared = shared_action(m).filter(|_| window.is_none());
    let item = plain(mtm, &m.caption, shared.unwrap_or(sel!(menuCommand:)), "");
    if shared.is_none() {
        unsafe { item.setTarget(Some(delegate)) };
        let tag = ITEMS.with(|i| {
            let mut items = i.borrow_mut();
            items.push((window, MenuItem { children: vec![], ..m.clone() }));
            items.len() - 1
        });
        item.setTag(tag as isize);
    }
    if let Some((key, flags)) = m.key.as_ref().and_then(keys::equivalent) {
        item.setKeyEquivalent(&NSString::from_str(&key));
        item.setKeyEquivalentModifierMask(flags);
    }
    item.setEnabled(!m.disabled);
    item.setState(if m.checked { NSControlStateValueOn } else { NSControlStateValueOff });
    if !m.children.is_empty() {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&m.caption));
        menu.setAutoenablesItems(false);
        for c in &m.children {
            menu.addItem(&build(mtm, window, c, delegate));
        }
        item.setSubmenu(Some(&menu));
    } else if m.command.is_empty() {
        item.setEnabled(false);
    }
    item
}

pub fn activate(tag: isize) {
    let item = ITEMS.with(|i| i.borrow().get(tag as usize).cloned());
    if let Some((window, m)) = item {
        shell::later(move |s| {
            let window = window.or(s.app.active_window).filter(|w| s.app.window(*w).is_some());
            menu::activate(&mut s.app, window, &m);
        });
    }
}

/// Shows a context menu and waits until it is closed.
pub fn pop_up(mtm: MainThreadMarker, window: WindowId, name: &str, view: &RemexView, at: NSPoint) {
    let Some((items, delegate)) = with(|s| (menu::load(&mut s.app, name), s.delegate())) else { return };
    if items.is_empty() {
        return;
    }
    ITEMS.with(|i| i.borrow_mut().clear());
    changed();
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!(""));
    menu.setAutoenablesItems(false);
    for i in &items {
        menu.addItem(&build(mtm, Some(window), i, &delegate));
    }
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(view));
}
