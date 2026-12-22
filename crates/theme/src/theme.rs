//! UI themes: rules that give properties to a tree of controls.

use crate::color::{Color, Vars};
use remex_config::{Map, Packages, Settings, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// A set of attributes such as `selected` or `hover`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attrs(pub u64);

macro_rules! attributes {
    ($($name:ident $text:literal),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u8)]
        enum AttrIndex { $($name),* }
        impl Attrs {
            $(pub const $name: Attrs = Attrs(1 << AttrIndex::$name as u8);)*
            fn named(name: &str) -> Option<Attrs> {
                match name { $($text => Some(Attrs::$name),)* _ => None }
            }
        }
    };
}

attributes! {
    SELECTED "selected", HOVER "hover", PRESSED "pressed", DISABLED "disabled", FOCUSED "focused",
    FILE_LIGHT "file_light", FILE_MEDIUM "file_medium", FILE_MEDIUM_DARK "file_medium_dark", FILE_DARK "file_dark",
    DIRTY "dirty", HIGHLIGHTED "highlighted", TRANSIENT "transient", ADDED "added", DELETED "deleted",
    MODIFIED "modified", UNTRACKED "untracked", UNMERGED "unmerged", STAGED "staged", MISSING "missing",
    IGNORED "ignored", EXPANDED "expanded", EXPANDABLE "expandable", CHECKED "checked", DARK "dark",
    LEFT "left", RIGHT "right", LEFT_OF_SELECTED "left_of_selected", RIGHT_OF_SELECTED "right_of_selected",
    LEFT_OF_HOVER "left_of_hover", RIGHT_OF_HOVER "right_of_hover", LEFT_OVERHANG "left_overhang",
    RIGHT_OVERHANG "right_overhang", HORIZONTAL "horizontal", SELECTABLE "selectable", SCROLLABLE "scrollable",
    PANEL_VISIBLE "panel_visible", MULTIPLE "multiple", CONFLICTED "conflicted", PACKED "packed", MULTI "multi",
}

impl Attrs {
    pub fn with(self, other: Attrs, on: bool) -> Attrs {
        if on { Attrs(self.0 | other.0) } else { self }
    }

    pub fn has(self, other: Attrs) -> bool {
        self.0 & other.0 == other.0
    }

    /// The attribute that tells how bright the color scheme is.
    pub fn brightness(bg: Color) -> Attrs {
        match bg.brightness() {
            b if b > 0.75 => Attrs::FILE_LIGHT,
            b if b > 0.5 => Attrs::FILE_MEDIUM,
            b if b > 0.25 => Attrs::FILE_MEDIUM_DARK,
            _ => Attrs::FILE_DARK,
        }
    }
}

/// A control as rules see it. `class` may hold several names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Node<'a> {
    pub class: &'a str,
    pub attrs: Attrs,
}

#[derive(Debug, Default)]
struct Matcher {
    classes: Vec<String>,
    on: u64,
    off: u64,
    /// Requires an attribute that no control ever has.
    never: bool,
}

impl Matcher {
    fn parse(v: &Value) -> Matcher {
        let mut m = Matcher::default();
        m.classes.extend(v.str("class").unwrap_or("").split_whitespace().map(str::to_owned));
        for a in v.get("attributes").map_or(&[][..], Value::items).iter().filter_map(Value::as_str) {
            match (a.strip_prefix('!'), Attrs::named(a.trim_start_matches('!'))) {
                (None, Some(b)) => m.on |= b.0,
                (Some(_), Some(b)) => m.off |= b.0,
                (None, None) => m.never = true,
                (Some(_), None) => {}
            }
        }
        m
    }

    fn matches(&self, n: &Node) -> bool {
        !self.never
            && n.attrs.0 & self.on == self.on
            && n.attrs.0 & self.off == 0
            && self.classes.iter().all(|c| n.class.split(' ').any(|x| x == c))
    }
}

struct Rule {
    node: Matcher,
    /// Outermost first.
    parents: Vec<Matcher>,
    props: Vec<(String, Value)>,
}

impl Rule {
    /// `path` runs from the window to the control itself.
    fn matches(&self, path: &[Node]) -> bool {
        let Some((node, mut above)) = path.split_last() else { return false };
        self.node.matches(node)
            && self.parents.iter().rev().all(|p| {
                let at = above.iter().rposition(|n| p.matches(n));
                above = &above[..at.unwrap_or(0)];
                at.is_some()
            })
    }
}

/// A number that moves to its target over time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    pub target: f32,
    /// Change per second; 0 jumps.
    pub speed: f32,
    pub smooth: bool,
}

impl Tween {
    pub const fn fixed(target: f32) -> Tween {
        Tween { target, speed: 0.0, smooth: false }
    }

    fn parse(v: &Value) -> Option<Tween> {
        if let Some(n) = v.as_f64() {
            return Some(Tween::fixed(n as f32));
        }
        Some(Tween {
            target: v.get("target")?.as_f64()? as f32,
            speed: v.get("speed").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            smooth: v.str("interpolation") == Some("smoothstep"),
        })
    }
}

/// One of the four images or colors stacked behind a control.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub texture: Option<String>,
    pub tint: Option<Color>,
    pub opacity: Tween,
    /// Left, top, right, bottom: parts of the texture that do not stretch.
    pub inner_margin: [f32; 4],
    pub draw_center: bool,
    pub repeat: bool,
}

/// The properties of a control, after all rules were applied.
#[derive(Debug, Default)]
pub struct Props {
    values: HashMap<String, (Value, Option<Color>)>,
    /// Only the layers that can be visible.
    pub layers: Vec<Layer>,
}

impl Props {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key).map(|v| &v.0)
    }

    pub fn color(&self, key: &str) -> Option<Color> {
        self.values.get(key)?.1
    }

    pub fn num(&self, key: &str) -> Option<f32> {
        self.get(key)?.as_f64().map(|n| n as f32)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub fn tween(&self, key: &str) -> Option<Tween> {
        Tween::parse(self.get(key)?)
    }

    pub fn size(&self, key: &str) -> Option<[f32; 2]> {
        let v = self.get(key)?.items();
        Some([v.first()?.as_f64()? as f32, v.get(1)?.as_f64()? as f32])
    }

    /// Left, top, right, bottom.
    pub fn margin(&self, key: &str) -> [f32; 4] {
        self.get(key).map_or([0.0; 4], margin)
    }
}

/// One number for all sides, two for each axis, or all four.
fn margin(v: &Value) -> [f32; 4] {
    if let Some(n) = v.as_f64() {
        return [n as f32; 4];
    }
    let n: Vec<f32> = v.items().iter().filter_map(|v| v.as_f64().map(|n| n as f32)).collect();
    match n[..] {
        [a] => [a; 4],
        [x, y] => [x, y, x, y],
        [l, t, r, b, ..] => [l, t, r, b],
        _ => [0.0; 4],
    }
}

pub struct Theme {
    pub name: String,
    rules: Vec<Rule>,
    /// Rules by the first class they need; those without one are under "".
    by_class: HashMap<String, Vec<usize>>,
    cache: RefCell<HashMap<u64, Rc<Props>>>,
    /// How many properties use variables that nothing defines.
    unresolved: usize,
}

impl Theme {
    /// Loads a theme by file name, merging all files of that name. `vars` are
    /// the variables of the color scheme.
    pub fn load(packages: &Packages, name: &str, settings: &Settings, vars: &Vars) -> Option<Theme> {
        let (mut all_vars, mut rules) = (vars.clone(), Vec::new());
        collect(packages, name, 0, &mut all_vars, &mut rules)?;
        Some(Theme::build(name, &rules, &all_vars, settings))
    }

    pub fn from_value(name: &str, v: Value, settings: &Settings, vars: &Vars) -> Theme {
        let (mut all_vars, mut rules) = (vars.clone(), Vec::new());
        add_file(v, &mut all_vars, &mut rules);
        Theme::build(name, &rules, &all_vars, settings)
    }

    fn build(name: &str, rules: &[Value], vars: &Vars, settings: &Settings) -> Theme {
        let platform = match std::env::consts::OS {
            "macos" => "osx",
            other => other,
        };
        let applies = |r: &Value| {
            let here =
                r.get("platforms").is_none_or(|p| p.items().iter().any(|p| p.as_str() == Some(platform)));
            here && r.get("settings").is_none_or(|s| settings_match(s, settings))
        };
        let mut theme = Theme {
            name: name.to_owned(),
            rules: Vec::new(),
            by_class: HashMap::new(),
            cache: RefCell::default(),
            unresolved: 0,
        };
        for r in rules.iter().filter(|r| applies(r)) {
            let node = Matcher::parse(r);
            let parents = r.get("parents").map_or(&[][..], Value::items).iter().map(Matcher::parse).collect();
            let meta = ["class", "attributes", "parents", "settings", "platforms"];
            let mut unresolved = 0;
            let props = (r.as_object().iter().flat_map(|m| m.iter()))
                .filter(|(k, _)| !meta.contains(k))
                .map(|(k, v)| {
                    let value = resolve(v, vars, 0);
                    unresolved += usize::from(value.is_null() && !v.is_null());
                    (k.to_owned(), value)
                })
                .collect();
            theme.unresolved += unresolved;
            let class = node.classes.first().cloned().unwrap_or_default();
            theme.by_class.entry(class).or_default().push(theme.rules.len());
            theme.rules.push(Rule { node, parents, props });
        }
        theme
    }

    /// Number of rules in use, and of properties whose variables are unknown.
    pub fn stats(&self) -> (usize, usize) {
        (self.rules.len(), self.unresolved)
    }

    /// Properties of the last control in `path`, which starts at the window.
    pub fn props(&self, path: &[Node]) -> Rc<Props> {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        let key = h.finish();
        if let Some(p) = self.cache.borrow().get(&key) {
            return p.clone();
        }
        let props = Rc::new(self.compute(path));
        self.cache.borrow_mut().insert(key, props.clone());
        props
    }

    fn compute(&self, path: &[Node]) -> Props {
        let class = path.last().map_or("", |n| n.class);
        let mut candidates: Vec<usize> =
            (class.split(' ').chain([""])).filter_map(|c| self.by_class.get(c)).flatten().copied().collect();
        candidates.sort_unstable();
        candidates.dedup();
        let mut values: HashMap<String, (Value, Option<Color>)> = HashMap::new();
        for rule in candidates.into_iter().map(|i| &self.rules[i]).filter(|r| r.matches(path)) {
            for (k, v) in &rule.props {
                values.insert(k.clone(), (v.clone(), value_color(v)));
            }
        }
        let get = |i: usize, key: &str| values.get(&format!("layer{i}.{key}"));
        let layers = (0..4).filter_map(|i| {
            let opacity = get(i, "opacity").and_then(|v| Tween::parse(&v.0)).unwrap_or(Tween::fixed(0.0));
            let texture = get(i, "texture").and_then(|v| {
                // Animated textures show their first frame.
                let first = v.0.get("keyframes").and_then(|k| k.items().first());
                first.unwrap_or(&v.0).as_str().filter(|t| !t.is_empty()).map(str::to_owned)
            });
            let tint = get(i, "tint").and_then(|v| v.1);
            (texture.is_some() || tint.is_some()).then(|| Layer {
                texture,
                tint,
                opacity,
                inner_margin: get(i, "inner_margin").map_or([0.0; 4], |v| margin(&v.0)),
                draw_center: get(i, "draw_center").and_then(|v| v.0.as_bool()).unwrap_or(true),
                repeat: get(i, "repeat").and_then(|v| v.0.as_bool()).unwrap_or(false),
            })
        });
        let layers = layers.collect();
        Props { values, layers }
    }
}

/// Reads a theme and what it extends. `None` if there is no such theme.
fn collect(
    packages: &Packages,
    name: &str,
    depth: usize,
    vars: &mut Vars,
    rules: &mut Vec<Value>,
) -> Option<()> {
    let file = name.rsplit('/').next()?;
    let mut found = None;
    for path in packages.named(file) {
        let Some(v) = packages.read_json(&path) else { continue };
        if let Some(base) = v.str("extends").filter(|b| *b != file && depth < 8) {
            collect(packages, base, depth + 1, vars, rules);
        }
        add_file(v, vars, rules);
        found = Some(());
    }
    found
}

/// Old themes are a plain list of rules.
fn add_file(v: Value, vars: &mut Vars, rules: &mut Vec<Value>) {
    match v {
        Value::Array(list) => rules.extend(list),
        Value::Object(mut map) => {
            for (k, v) in map.get("variables").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
                // Variables can hold any value, so keep what is not text as JSON.
                let text = v.as_str().map_or_else(|| remex_config::json::to_string(v), str::to_owned);
                vars.insert(k.to_owned(), text);
            }
            if let Some(Value::Array(list)) = map.remove("rules") {
                rules.extend(list);
            }
        }
        _ => {}
    }
}

/// Replaces variables and turns color expressions into plain colors.
fn resolve(v: &Value, vars: &Vars, depth: usize) -> Value {
    match v {
        Value::Str(s) if depth < 16 => {
            if let Some(name) = s.trim().strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
                let Some(text) = vars.get(name.trim()) else { return Value::Null };
                let value = match text.as_bytes().first() {
                    Some(b'{' | b'[' | b'0'..=b'9' | b'-' | b't' | b'f' | b'n') => {
                        remex_config::json::parse(text).ok()
                    }
                    _ => None,
                };
                return resolve(&value.unwrap_or_else(|| text.as_str().into()), vars, depth + 1);
            }
            if s.contains('(')
                && let Some(c) = Color::eval(s, vars)
            {
                return c.to_hex().into();
            }
            v.clone()
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| resolve(v, vars, depth)).collect()),
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m.iter() {
                out.insert(k, resolve(v, vars, depth));
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }
}

/// Old themes write colors as lists of numbers up to 255.
fn value_color(v: &Value) -> Option<Color> {
    if let Some(s) = v.as_str() {
        return Color::parse(s);
    }
    let n: Option<Vec<f32>> = v.as_array()?.iter().map(|v| v.as_f64().map(|n| n as f32 / 255.0)).collect();
    match n?[..] {
        [r, g, b] => Some(Color::new(r, g, b, 1.0)),
        [r, g, b, a] => Some(Color::new(r, g, b, a)),
        _ => None,
    }
}

fn settings_match(v: &Value, settings: &Settings) -> bool {
    match v {
        Value::Object(map) => map.iter().all(|(k, want)| {
            let have = settings.get(k);
            let is = |w: &Value| have == Some(w) || (have.is_none() && w.as_str() == Some(""));
            want.as_array().map_or_else(|| is(want), |list| list.iter().any(is))
        }),
        _ => v.items().iter().filter_map(Value::as_str).all(|k| match k.strip_prefix('!') {
            Some(k) => !settings.get(k).is_some_and(Value::truthy),
            None => settings.get(k).is_some_and(Value::truthy),
        }),
    }
}
