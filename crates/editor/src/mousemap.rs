//! What packages do with the buttons of the mouse.

use crate::keymap::{Condition, conditions, mods_of, own_files};
use remex_config::{Packages, Value};

#[derive(Clone, Debug)]
pub struct MouseBinding {
    /// `button1` to `button5`, `scroll_up` or `scroll_down`.
    button: String,
    /// Clicks that it is for, or any number of them.
    count: Option<usize>,
    /// Keys that are held, or any.
    mods: Option<u8>,
    /// Runs when the button goes down.
    pub press: Option<(String, Value)>,
    /// Runs when the button goes up.
    pub release: Option<(String, Value)>,
    context: Vec<Condition>,
}

#[derive(Default)]
pub struct Mousemap(Vec<MouseBinding>);

impl Mousemap {
    pub fn load(packages: &Packages) -> Mousemap {
        let files = own_files(packages, "sublime-mousemap");
        let read = |f: &String| packages.read_json(f).map_or(vec![], |v| v.items().to_vec());
        Mousemap(files.iter().flat_map(read).filter_map(|v| parse(&v)).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Finds what a click does. Later bindings take precedence.
    pub fn find(
        &self,
        button: &str,
        held: u8,
        clicks: usize,
        check: &mut dyn FnMut(&Condition) -> bool,
    ) -> Option<&MouseBinding> {
        self.0.iter().rev().find(|b| {
            b.button == button
                && b.count.is_none_or(|c| c == clicks)
                && b.mods.is_none_or(|m| m == held)
                && b.context.iter().all(&mut *check)
        })
    }
}

fn parse(v: &Value) -> Option<MouseBinding> {
    let command = |name: &str, args: &str| {
        Some((v.str(name).filter(|n| !n.is_empty())?.to_owned(), v.get(args).cloned().unwrap_or_default()))
    };
    let mods = match v.get("modifiers") {
        Some(list) => Some(list.items().iter().try_fold(0, |all, m| Some(all | mods_of(m.as_str()?)?))?),
        None => None,
    };
    Some(MouseBinding {
        button: v.str("button")?.to_owned(),
        count: v.get("count").and_then(Value::as_i64).map(|n| n as usize),
        mods,
        press: command("press_command", "press_args"),
        release: command("command", "args"),
        context: conditions(v)?,
    })
}
