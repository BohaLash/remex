//! Scope-dependent metadata from `.tmPreferences` files: indentation rules,
//! comment markers, symbols and folding.

use remex_config::{Map, Packages, Value, plist};
use remex_regex::{Captures, Options, Regex, Scratch};
use remex_syntax::{ScopeStack, Selector};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Which lists a symbol belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SymbolKind {
    pub listed: bool,
    pub definition: bool,
    pub reference: bool,
}

struct Entry {
    selector: Selector,
    settings: Map,
}

#[derive(Default)]
pub struct Metadata {
    entries: Vec<Entry>,
    /// Entries that have a given key.
    by_key: HashMap<String, Vec<usize>>,
    regexes: Mutex<HashMap<String, Option<Arc<Regex>>>>,
    symbol_rules: Mutex<HashMap<ScopeStack, SymbolRule>>,
}

type SymbolRule = Option<(usize, SymbolKind)>;

pub struct Comments {
    pub line: Vec<(String, bool)>,
    pub block: Vec<(String, String, bool)>,
}

#[derive(Clone, Debug)]
pub struct FoldScope {
    pub begin: Selector,
    pub end: Selector,
    pub exclude_newlines: bool,
}

impl Metadata {
    pub fn load(packages: &Packages) -> Metadata {
        let paths = packages.find(|p| p.ends_with(".tmPreferences") || p.ends_with(".tmpreferences"));
        let values = paths.iter().filter_map(|p| plist::parse(&packages.read_text(p)?));
        Metadata::from_values(values)
    }

    pub fn from_values(values: impl Iterator<Item = Value>) -> Metadata {
        let mut m = Metadata::default();
        for v in values {
            let Some(settings) = v.get("settings").and_then(Value::as_object) else { continue };
            for (k, _) in settings.iter() {
                m.by_key.entry(k.to_owned()).or_default().push(m.entries.len());
            }
            m.entries.push(Entry {
                selector: Selector::new(v.str("scope").unwrap_or("")),
                settings: settings.clone(),
            });
        }
        m
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The most specific entry with `key`; the later one among equals.
    fn find(&self, key: &str, scopes: ScopeStack) -> Option<(usize, &Value)> {
        let mut best: Option<(f64, usize)> = None;
        for &i in self.by_key.get(key)? {
            if let Some(score) = self.entries[i].selector.score(scopes)
                && best.is_none_or(|b| score >= b.0)
            {
                best = Some((score, i));
            }
        }
        let i = best?.1;
        Some((i, self.entries[i].settings.get(key)?))
    }

    pub fn get(&self, key: &str, scopes: ScopeStack) -> Option<&Value> {
        self.find(key, scopes).map(|f| f.1)
    }

    pub fn flag(&self, key: &str, scopes: ScopeStack) -> Option<bool> {
        self.get(key, scopes).map(Value::truthy)
    }

    /// A pattern setting, compiled once. Empty patterns count as missing.
    pub fn regex(&self, key: &str, scopes: ScopeStack) -> Option<Arc<Regex>> {
        let text = self.get(key, scopes)?.as_str().filter(|t| !t.is_empty())?;
        let mut cache = self.regexes.lock().unwrap();
        cache.entry(text.to_owned()).or_insert_with(|| Regex::new(text).ok().map(Arc::new)).clone()
    }

    /// The rule that makes text with these scopes a symbol.
    pub fn symbol_rule(&self, scopes: ScopeStack) -> SymbolRule {
        if let Some(known) = self.symbol_rules.lock().unwrap().get(&scopes) {
            return *known;
        }
        let rule = self.find_symbol_rule(scopes);
        self.symbol_rules.lock().unwrap().insert(scopes, rule);
        rule
    }

    fn find_symbol_rule(&self, scopes: ScopeStack) -> SymbolRule {
        let list = self.find("showInSymbolList", scopes).filter(|v| v.1.truthy());
        let definition = self.find("showInIndexedSymbolList", scopes).filter(|v| v.1.truthy());
        let reference = self.find("showInIndexedReferenceList", scopes).filter(|v| v.1.truthy());
        let kind = SymbolKind {
            listed: list.is_some(),
            definition: definition.is_some(),
            reference: reference.is_some() && definition.is_none(),
        };
        Some((list.or(definition).or(reference)?.0, kind))
    }

    /// The name of a symbol as shown in lists or as stored in the index.
    pub fn symbol_name(&self, name: &str, scopes: ScopeStack, indexed: bool) -> String {
        let own = indexed.then(|| self.get("symbolIndexTransformation", scopes)).flatten();
        let rules = own.or_else(|| self.get("symbolTransformation", scopes)).and_then(Value::as_str);
        let text = rules.map_or_else(|| name.to_owned(), |r| transform(r, name));
        // Blanks at the start show the level, such as that of headings.
        match indexed {
            true => text.split_whitespace().collect::<Vec<_>>().join(" "),
            false => text.replace('\n', " "),
        }
    }

    pub fn shell_vars(&self, scopes: ScopeStack) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let Some(list) = self.get("shellVariables", scopes) else { return out };
        for v in list.items() {
            if let (Some(name), Some(value)) = (v.str("name"), v.str("value")) {
                out.insert(name.to_owned(), value.to_owned());
            }
        }
        out
    }

    pub fn comments(&self, scopes: ScopeStack) -> Comments {
        let vars = self.shell_vars(scopes);
        let mut out = Comments { line: vec![], block: vec![] };
        for i in 1..=10 {
            let suffix = if i == 1 { String::new() } else { format!("_{i}") };
            let get = |name: &str| vars.get(&format!("{name}{suffix}")).cloned();
            let Some(start) = get("TM_COMMENT_START") else { continue };
            let no_indent = get("TM_COMMENT_DISABLE_INDENT").as_deref() == Some("yes");
            match get("TM_COMMENT_END") {
                Some(end) => out.block.push((start, end, no_indent)),
                None => out.line.push((start, no_indent)),
            }
        }
        out
    }

    pub fn fold_scopes(&self, scopes: ScopeStack) -> Vec<FoldScope> {
        let list = self.get("foldScopes", scopes).map_or(&[][..], Value::items);
        list.iter()
            .filter_map(|v| {
                Some(FoldScope {
                    begin: Selector::new(v.str("begin")?),
                    end: Selector::new(v.str("end")?),
                    exclude_newlines: v.get("excludeTrailingNewlines").is_some_and(Value::truthy),
                })
            })
            .collect()
    }
}

/// Applies `s/pattern/replacement/flags;` rules.
fn transform(rules: &str, name: &str) -> String {
    let mut text = name.to_owned();
    let mut rest = rules;
    while let Some(at) = rest.find("s/") {
        let mut parts = [String::new(), String::new()];
        let mut chars = rest[at + 2..].char_indices();
        let mut n = 0;
        let mut end = rest.len();
        while let Some((i, c)) = chars.next() {
            if c == '/' {
                n += 1;
                if n == 2 {
                    end = at + 2 + i + 1;
                    break;
                }
            } else if c == '\\' {
                if let Some((_, next)) = chars.next() {
                    if next != '/' {
                        parts[n].push('\\');
                    }
                    parts[n].push(next);
                }
            } else {
                parts[n].push(c);
            }
        }
        let flags_end = rest[end..].find([';', '\n', '#']).map_or(rest.len(), |i| end + i);
        let flags = rest[end..flags_end].trim();
        let options = Options { ignore_case: flags.contains('i'), ..Options::default() };
        if let Ok(re) = Regex::with_options(&parts[0], options) {
            text = replace(&re, &text, &parts[1], flags.contains('g'));
        }
        rest = &rest[flags_end..];
        // Skip a comment up to the end of its line.
        if rest.starts_with('#') || rest.starts_with(';') {
            let line = rest.find('\n').unwrap_or(rest.len());
            let comment = rest.find('#').filter(|c| *c < line);
            rest = &rest[comment.map_or(1, |_| line).min(rest.len())..];
        }
    }
    text
}

pub fn replace(re: &Regex, text: &str, with: &str, all: bool) -> String {
    let (mut scratch, mut caps) = (Scratch::default(), Captures::default());
    let (mut out, mut at, mut from) = (String::new(), 0, 0);
    while from <= text.len() && re.find_at(text.as_bytes(), from, &mut scratch, &mut caps) {
        out.push_str(&text[at..caps.start()]);
        out.push_str(&crate::snippet::expand_replacement(with, text, &caps));
        at = caps.end();
        from = if caps.end() > caps.start() { at } else { text.len().min(at) + 1 };
        while from < text.len() && !text.is_char_boundary(from) {
            from += 1;
        }
        if !all {
            break;
        }
    }
    out.push_str(&text[at..]);
    out
}
