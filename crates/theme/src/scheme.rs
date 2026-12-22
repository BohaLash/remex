//! Color schemes: which style a scope gets.

use crate::color::{Color, Vars};
use remex_config::{Map, Packages, Value, json};
use remex_syntax::{ScopeStack, Selector};
use std::cell::RefCell;
use std::collections::HashMap;

/// How a run of text looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub fg: Color,
    pub bg: Option<Color>,
    /// Foreground inside a selection, if it differs.
    pub selection_fg: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub stippled: bool,
    pub squiggly: bool,
    pub glow: bool,
    /// Colors to pick from by the text of the token.
    pub hashed: Vec<Color>,
}

struct Rule {
    selector: Selector,
    fg: Option<Color>,
    hashed: Vec<Color>,
    bg: Option<Color>,
    adjust: Option<String>,
    selection_fg: Option<Color>,
    font_style: Option<String>,
    /// The file, line and column of its foreground.
    source: Option<Value>,
}

pub struct ColorScheme {
    pub name: String,
    pub path: String,
    globals: HashMap<String, Color>,
    options: HashMap<String, String>,
    vars: Vars,
    rules: Vec<Rule>,
    styles: RefCell<HashMap<ScopeStack, std::rc::Rc<Style>>>,
}

/// Names of the hue variables and the hues they stand for.
const HUES: [(&str, f32, u32); 8] = [
    ("--redish", 0.0, 0xe0_40_40),
    ("--orangish", 30.0, 0xe0_90_30),
    ("--yellowish", 55.0, 0xd8_c0_30),
    ("--greenish", 120.0, 0x50_b0_50),
    ("--cyanish", 180.0, 0x40_b0_b0),
    ("--bluish", 215.0, 0x40_80_e0),
    ("--purplish", 275.0, 0x90_50_d0),
    ("--pinkish", 320.0, 0xe0_60_b0),
];

impl ColorScheme {
    /// Loads a scheme by file name or by path below `Packages/`. All files
    /// with the same name are merged, in package order.
    pub fn load(packages: &Packages, name: &str) -> Option<ColorScheme> {
        ColorScheme::load_depth(packages, name, 0)
            .map(|(map, path)| ColorScheme::from_value(&Value::Object(map), &path))
    }

    fn load_depth(packages: &Packages, name: &str, depth: usize) -> Option<(Map, String)> {
        let file = name.rsplit('/').next()?;
        let mut paths = packages.named(file);
        // Schemes may be converted in place, so either format will do.
        if paths.is_empty()
            && let Some(stem) = file.strip_suffix(".tmTheme")
        {
            paths = packages.named(&format!("{stem}.sublime-color-scheme"));
        }
        // An exact path decides where the base of the scheme comes from.
        if name.contains('/')
            && let Some(at) = paths.iter().position(|p| p == name)
        {
            let own = paths.remove(at);
            paths.retain(|p| p.starts_with("Packages/User/"));
            paths.insert(0, own);
        }
        let mut merged: Option<Map> = None;
        let mut first = String::new();
        for path in paths {
            let text = packages.read_text(&path);
            let value = if path.ends_with(".tmTheme") {
                text.and_then(|t| remex_config::plist::parse(&t)).map(|v| convert(&v))
            } else {
                text.and_then(|t| Some(with_places(json::parse(&t).ok()?, &t, &path)))
            };
            let Some(Value::Object(mut map)) = value else { continue };
            if let Some(base) = map.get("extends").and_then(Value::as_str).map(str::to_owned)
                && base != file
                && depth < 8
                && let Some((base, _)) = ColorScheme::load_depth(packages, &base, depth + 1)
            {
                map = merge(base, map);
            }
            merged = Some(match merged {
                Some(below) => merge(below, map),
                None => {
                    first = path;
                    map
                }
            });
        }
        Some((merged?, first))
    }

    pub fn from_value(v: &Value, path: &str) -> ColorScheme {
        let mut vars = Vars::new();
        for (k, v) in v.get("variables").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
            vars.extend(v.as_str().map(|v| (k.to_owned(), v.to_owned())));
        }
        let (mut globals, mut options) = (HashMap::new(), HashMap::new());
        for (k, v) in v.get("globals").and_then(Value::as_object).iter().flat_map(|m| m.iter()) {
            let Some(text) = v.to_text() else { continue };
            match Color::eval(&text, &vars) {
                Some(c) => drop(globals.insert(k.to_owned(), c)),
                None => drop(options.insert(k.to_owned(), text)),
            }
        }
        let color = |r: &Value, key: &str| r.str(key).and_then(|t| Color::eval(t, &vars));
        let rules: Vec<Rule> = (v.get("rules").map_or(&[][..], Value::items).iter())
            .filter_map(|r| {
                let list = r.get("foreground").and_then(Value::as_array).unwrap_or_default();
                Some(Rule {
                    selector: Selector::new(r.str("scope")?),
                    fg: color(r, "foreground"),
                    hashed: list.iter().filter_map(|c| Color::eval(c.as_str()?, &vars)).collect(),
                    bg: color(r, "background"),
                    adjust: r.str("foreground_adjust").map(str::to_owned),
                    selection_fg: color(r, "selection_foreground"),
                    font_style: r.str("font_style").map(str::to_owned),
                    source: r.get(SOURCE).cloned(),
                })
            })
            .collect();
        let stem = path.rsplit('/').next().unwrap_or(path);
        let stem = stem.rsplit_once('.').map_or(stem, |s| s.0);
        let mut scheme = ColorScheme {
            name: v.str("name").unwrap_or(stem).to_owned(),
            path: path.to_owned(),
            globals,
            options,
            vars,
            rules,
            styles: RefCell::default(),
        };
        scheme.define_theme_vars();
        scheme
    }

    /// Variables such as `--background` that UI themes and popups use.
    fn define_theme_vars(&mut self) {
        let (bg, fg) = (self.background(), self.foreground());
        let mut set = |k: &str, c: Color| {
            self.vars.entry(k.to_owned()).or_insert_with(|| c.to_hex());
        };
        set("--background", bg);
        set("--foreground", fg);
        let candidates: Vec<Color> =
            self.rules.iter().flat_map(|r| r.fg.into_iter().chain(r.hashed.iter().copied())).collect();
        for (name, hue, fallback) in HUES {
            let near = candidates
                .iter()
                .filter_map(|c| {
                    let [h, s, l] = c.to_hsl();
                    let off = ((h - hue + 540.0).rem_euclid(360.0) - 180.0).abs();
                    let vivid = s > 0.25 && (0.2..0.92).contains(&l) && c.a > 0.5;
                    (vivid && off < 28.0).then_some((off - s * 10.0, *c))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let [_, r, g, b] = fallback.to_be_bytes();
            set(name, near.map_or(Color::from_rgba8([r, g, b, 255]), |n| n.1));
        }
        let accent = self.globals.get("accent").copied();
        let accent = accent.or_else(|| Color::eval("var(--bluish)", &self.vars)).unwrap_or(fg);
        self.vars.entry("--accent".into()).or_insert_with(|| accent.to_hex());
    }

    pub fn vars(&self) -> &Vars {
        &self.vars
    }

    pub fn global(&self, key: &str) -> Option<Color> {
        self.globals.get(key).copied()
    }

    /// All colors that are not of a scope, with those that every scheme has.
    pub fn colors(&self) -> Vec<(&str, Color)> {
        let mut all: std::collections::BTreeMap<&str, Color> = self.palette().into_iter().collect();
        let accent = all.get("bluish").copied();
        all.extend(accent.map(|c| ("accent", c)));
        all.extend([("background", self.background()), ("foreground", self.foreground())]);
        all.extend([("caret", self.foreground()), ("gutter", self.background())]);
        let given = self.globals.iter().filter(|(name, _)| *name != "background");
        all.extend(given.map(|(name, c)| (name.as_str(), *c)));
        all.into_iter().collect()
    }

    /// A global that is not a color, such as `brackets_options`.
    pub fn option(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }

    pub fn background(&self) -> Color {
        // The background has nothing to shine through to.
        self.global("background").map_or(Color::WHITE, |c| c.over(Color::WHITE))
    }

    pub fn foreground(&self) -> Color {
        let on = self.background();
        self.global("foreground").unwrap_or(if on.brightness() < 0.5 { Color::WHITE } else { Color::BLACK })
    }

    /// The colors by name that a scheme gives to themes, such as `redish`.
    pub fn palette(&self) -> Vec<(&str, Color)> {
        let color = |name: &str| Color::eval(self.vars.get(name)?, &self.vars);
        HUES.iter().filter_map(|(name, ..)| Some((&name[2..], color(name)?))).collect()
    }

    pub fn is_dark(&self) -> bool {
        self.background().brightness() < 0.5
    }

    /// The style of a scope. Each property comes from the most specific rule
    /// that has it; among equals the later one wins.
    pub fn style(&self, scopes: ScopeStack) -> std::rc::Rc<Style> {
        if let Some(s) = self.styles.borrow().get(&scopes) {
            return s.clone();
        }
        let style = std::rc::Rc::new(self.compute(scopes));
        self.styles.borrow_mut().insert(scopes, style.clone());
        style
    }

    /// The file, line and column that the foreground of a scope comes from.
    pub fn source(&self, scopes: ScopeStack) -> Option<(&str, i64, i64)> {
        let mut best = None;
        for rule in self.rules.iter().filter(|r| r.fg.is_some() || !r.hashed.is_empty()) {
            let Some(score) = rule.selector.score(scopes) else { continue };
            if best.is_none_or(|(s, _)| score >= s) {
                best = Some((score, rule));
            }
        }
        let place = best?.1.source.as_ref()?.items();
        Some((place.first()?.as_str()?, place.get(1)?.as_i64()?, place.get(2)?.as_i64()?))
    }

    fn compute(&self, scopes: ScopeStack) -> Style {
        let mut style = Style { fg: self.foreground(), ..Style::default() };
        let mut best = [f64::NEG_INFINITY; 5];
        let mut adjust = None;
        for rule in &self.rules {
            let Some(score) = rule.selector.score(scopes) else { continue };
            let mut wins = |i: usize, present: bool| {
                let wins = present && score >= best[i];
                if wins {
                    best[i] = score;
                }
                wins
            };
            if wins(0, rule.fg.is_some() || !rule.hashed.is_empty()) {
                style.fg = rule.fg.or(rule.hashed.first().copied()).unwrap_or(style.fg);
                style.hashed.clone_from(&rule.hashed);
            }
            if wins(1, rule.bg.is_some()) {
                style.bg = rule.bg;
            }
            if wins(2, rule.adjust.is_some()) {
                adjust = rule.adjust.as_deref();
            }
            if wins(3, rule.selection_fg.is_some()) {
                style.selection_fg = rule.selection_fg;
            }
            if wins(4, rule.font_style.is_some()) {
                let has = |w: &str| rule.font_style.iter().any(|f| f.split_whitespace().any(|x| x == w));
                style.bold = has("bold");
                style.italic = has("italic");
                style.underline = has("underline");
                style.stippled = has("stippled_underline");
                style.squiggly = has("squiggly_underline");
                style.glow = has("glow");
            }
        }
        if let (Some(a), Some(_)) = (adjust, style.bg) {
            style.fg = style.fg.adjust(a, &self.vars);
        }
        style
    }
}

/// Key in a rule for where its foreground was written.
const SOURCE: &str = "source of the rule";

/// Notes in each rule where it was written, as rules of many files are merged.
fn with_places(mut scheme: Value, text: &str, path: &str) -> Value {
    if let Value::Object(map) = &mut scheme
        && let Some(Value::Array(rules)) = map.get_mut("rules")
        && let Ok(places) = json::places_in_list(text, "rules", "foreground")
    {
        for (rule, place) in rules.iter_mut().zip(places) {
            if let (Value::Object(rule), Some((line, column))) = (rule, place) {
                let place = vec![path.into(), (line as i64).into(), (column as i64).into()];
                rule.insert(SOURCE, Value::Array(place));
            }
        }
    }
    scheme
}

/// Variables and globals are replaced by key, rules are added at the end.
fn merge(mut below: Map, above: Map) -> Map {
    for (key, value) in above.0 {
        match (below.get_mut(&key), value) {
            (Some(Value::Object(a)), Value::Object(b)) => a.extend(b),
            (Some(Value::Array(a)), Value::Array(b)) => a.extend(b),
            (Some(a), b) => *a = b,
            (None, b) => below.insert(key, b),
        }
    }
    below
}

/// Rewrites a TextMate theme in the shape of a Sublime color scheme.
fn convert(v: &Value) -> Value {
    let (mut globals, mut rules) = (Map::new(), Vec::new());
    for entry in v.get("settings").map_or(&[][..], Value::items) {
        let Some(settings) = entry.get("settings").and_then(Value::as_object) else { continue };
        let Some(scope) = entry.str("scope").filter(|s| !s.trim().is_empty()) else {
            for (k, v) in settings.iter() {
                globals.insert(snake_case(k), hex(v));
            }
            continue;
        };
        let mut rule = Map::new();
        rule.insert("scope", scope);
        for (k, v) in settings.iter() {
            rule.insert(snake_case(k), hex(v));
        }
        rules.push(Value::Object(rule));
    }
    let mut out = Map::new();
    if let Some(name) = v.str("name") {
        out.insert("name", name);
    }
    out.insert("globals", Value::Object(globals));
    out.insert("rules", Value::Array(rules));
    Value::Object(out)
}

/// TextMate themes sometimes have stray spaces around colors.
fn hex(v: &Value) -> Value {
    v.as_str().map_or_else(|| v.clone(), |s| s.trim().into())
}

fn snake_case(key: &str) -> String {
    let mut out = String::new();
    for c in key.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}
