//! The menu bar and context menus.

use crate::keys;
use crate::shell::{self, Delegate, with};
use crate::view::{self, RemexView};
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSEventType,
    NSMenu, NSMenuItem, NSPasteboardTypeString,
};
use objc2_foundation::{NSArray, NSPoint, NSString, ns_string};
use remex_editor::WindowId;
use remex_ui::menu::{self, MenuItem};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// Tags of items count from here, far from those that the system uses.
const FIRST_TAG: isize = 1 << 32;
/// The tag of own lines in the window menu.
const LINE: isize = FIRST_TAG;

thread_local! {
    static MAIN: RefCell<Vec<MenuItem>> = const { RefCell::new(vec![]) };
    /// Commands of the items that there are, by their tag.
    static ITEMS: RefCell<HashMap<isize, (Option<WindowId>, MenuItem)>> = RefCell::default();
    static LAST_TAG: Cell<isize> = const { Cell::new(FIRST_TAG) };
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
            window_menu(mtm, &menu);
        }
    }
    NSApplication::sharedApplication(mtm).setMainMenu(Some(&bar));
}

/// The system adds the windows to this menu, and its own ways to arrange them.
fn window_menu(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.setAutoenablesItems(true);
    menu.addItem(&plain(mtm, "Minimize", sel!(performMiniaturize:), "m"));
    menu.addItem(&plain(mtm, "Zoom", sel!(performZoom:), ""));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&plain(mtm, "Bring All to Front", sel!(arrangeInFront:), ""));
    let app = NSApplication::sharedApplication(mtm);
    app.setWindowsMenu(Some(menu));
    // The first window had its title before there was a menu.
    for w in app.windows().iter().filter(|w| !w.isExcludedFromWindowsMenu()) {
        app.changeWindowsItem_title_filename(&w, &w.title(), false);
    }
}

/// Runs the menu item to which the user gave this key, if there is one.
pub fn run_custom(mtm: MainThreadMarker, e: &NSEvent) -> bool {
    let titles = keys::custom_items(e);
    if titles.is_empty() {
        return false;
    }
    load();
    titles.iter().any(|t| {
        // The system writes a path as `\u{1b}Edit\u{1b}Copy`.
        let path: Vec<&str> = t.split('\u{1b}').filter(|s| !s.is_empty()).collect();
        let exact = t.starts_with('\u{1b}');
        // Making the menus of the system takes longer than all the rest.
        if let Some(m) = MAIN.with(|m| find(&m.borrow(), &path, exact).cloned()) {
            if !m.disabled {
                run(None, m);
            }
            return true;
        }
        let bar = NSApplication::sharedApplication(mtm).mainMenu();
        bar.is_some_and(|bar| run_item(&bar, &path, exact))
    })
}

/// The first item with this title, or at this path.
fn find<'a>(items: &'a [MenuItem], path: &[&str], exact: bool) -> Option<&'a MenuItem> {
    let (first, rest) = path.split_first()?;
    items.iter().filter(|i| !i.separator).find_map(|i| match i.children.is_empty() {
        true => Some(i).filter(|i| i.caption == *first && rest.is_empty() && !i.command.is_empty()),
        false if exact => find(&i.children, rest, true).filter(|_| i.caption == *first),
        false => find(&i.children, path, false),
    })
}

/// Runs the first item of the system with this title, or at this path.
fn run_item(menu: &NSMenu, path: &[&str], exact: bool) -> bool {
    let Some((first, rest)) = path.split_first() else { return false };
    menu.itemArray().iter().enumerate().any(|(at, i)| {
        let sub = i.submenu();
        // Items of the bar have the title of their menu.
        let title = sub.as_ref().map_or(i.title(), |m| m.title()).to_string();
        match sub {
            Some(m) if exact => title == *first && run_item(&m, rest, true),
            Some(m) => run_item(&m, path, false),
            None if title == *first && rest.is_empty() && !i.isHidden() => {
                if i.isEnabled() {
                    menu.performActionForItemAtIndex(at as isize);
                }
                true
            }
            None => false,
        }
    })
}

fn load() {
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
        && app.keyWindow().is_some_and(|w| view::is_editor(&w))
}

pub fn fill(menu: &NSMenu, delegate: &Delegate) {
    if !only_looks_for_key(delegate.mtm()) {
        load();
        make(menu, delegate);
    }
}

/// Makes the items of a menu again.
fn make(menu: &NSMenu, delegate: &Delegate) {
    let mtm = delegate.mtm();
    let title = menu.title().to_string();
    let is_own = |i: &NSMenuItem| {
        i.isSeparatorItem() && i.tag() == LINE || ITEMS.with(|x| x.borrow().contains_key(&i.tag()))
    };
    let own: Vec<_> = menu.itemArray().iter().filter(|i| is_own(i)).collect();
    forget(menu);
    let items = MAIN.with(|m| m.borrow().iter().find(|m| m.caption == title).map(|m| m.children.clone()));
    let items = items.unwrap_or_default();
    if title == "Window" {
        // The other items belong to the system.
        own.iter().for_each(|i| menu.removeItem(i));
        for (at, i) in items.iter().enumerate() {
            let item = build(mtm, None, i, delegate);
            if i.separator {
                item.setTag(LINE);
            }
            menu.insertItem_atIndex(&item, at as isize);
        }
        return;
    }
    menu.removeAllItems();
    if title == "Remex" {
        return application_menu(mtm, menu, delegate);
    }
    for i in &items {
        menu.addItem(&build(mtm, None, i, delegate));
    }
}

/// Drops the commands of items that are about to be made again.
fn forget(menu: &NSMenu) {
    for i in menu.itemArray().iter() {
        ITEMS.with(|x| x.borrow_mut().remove(&i.tag()));
        if let Some(m) = i.submenu() {
            forget(&m);
        }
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
    let services = plain(mtm, "Services", sel!(submenuAction:), "");
    services.setSubmenu(Some(&services_menu(mtm)));
    menu.addItem(&services);
    line();
    menu.addItem(&plain(mtm, "Hide Remex", sel!(hide:), "h"));
    let others = plain(mtm, "Hide Others", sel!(hideOtherApplications:), "h");
    others.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    menu.addItem(&others);
    menu.addItem(&plain(mtm, "Show All", sel!(unhideAllApplications:), ""));
    line();
    menu.addItem(&plain(mtm, "Quit Remex", sel!(terminate:), "q"));
}

/// The menu that the system fills with what other applications can do with the
/// selected text. There is only one, which goes from menu to menu.
fn services_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let app = NSApplication::sharedApplication(mtm);
    if let Some(menu) = app.servicesMenu() {
        // A menu can only be in one place.
        if let Some(parent) = unsafe { menu.supermenu() } {
            parent
                .itemArray()
                .iter()
                .filter(|i| i.submenu().as_ref() == Some(&menu))
                .for_each(|i| i.setSubmenu(None));
        }
        return menu;
    }
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Services"));
    app.setServicesMenu(Some(&menu));
    let types = NSArray::from_slice(&[unsafe { NSPasteboardTypeString }]);
    app.registerServicesMenuSendTypes_returnTypes(&types, &types);
    menu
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
        let tag = LAST_TAG.get() + 1;
        LAST_TAG.set(tag);
        ITEMS.with(|i| i.borrow_mut().insert(tag, (window, MenuItem { children: vec![], ..m.clone() })));
        item.setTag(tag);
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
    if let Some((window, m)) = ITEMS.with(|i| i.borrow().get(&tag).cloned()) {
        run(window, m);
    }
}

fn run(window: Option<WindowId>, m: MenuItem) {
    shell::later(move |s| {
        let window = window.or(s.app.active_window).filter(|w| s.app.window(*w).is_some());
        menu::activate(&mut s.app, window, &m);
    });
}

/// Shows a context menu and waits until it is closed.
pub fn pop_up(mtm: MainThreadMarker, window: WindowId, name: &str, view: &RemexView, at: NSPoint) {
    let Some((items, delegate)) = with(|s| (menu::load(&mut s.app, name), s.delegate())) else { return };
    if items.is_empty() {
        return;
    }
    // Those of the last context menu.
    ITEMS.with(|i| i.borrow_mut().retain(|_, x| x.0.is_none()));
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!(""));
    menu.setAutoenablesItems(false);
    for i in &items {
        menu.addItem(&build(mtm, Some(window), i, &delegate));
    }
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(view));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_of_custom_shortcuts() {
        let item = |caption: &str, command: &str, children| MenuItem {
            caption: caption.into(),
            command: command.into(),
            children,
            ..Default::default()
        };
        let case = item("Case", "", vec![item("Upper", "upper", vec![]), item("Copy", "other", vec![])]);
        let bar = [item("Edit", "", vec![case, item("Copy", "copy", vec![])])];
        let run = |path: &[&str], exact| find(&bar, path, exact).map(|m| m.command.clone());
        assert_eq!(run(&["Upper"], false).as_deref(), Some("upper"));
        assert_eq!(run(&["Edit", "Copy"], true).as_deref(), Some("copy"));
        assert_eq!(run(&["Edit", "Case", "Copy"], true).as_deref(), Some("other"));
        assert_eq!(run(&["Upper"], true), None);
        assert_eq!(run(&["Case"], false), None);
        assert_eq!(run(&[], false), None);
    }
}
